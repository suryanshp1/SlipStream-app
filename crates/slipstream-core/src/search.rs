//! Zero-Python Native Meta-Search Engine (TorrDroid-style Built-In Public Providers + Torznab + Cardigann YAML).
//!
//! - 15 free, keyless public providers enabled out-of-the-box: general (`knaben`, `bitsearch`,
//!   `torrents_csv`, `apibay`, `archive_org`), legal open-access / FOSS / academic (`academic_torrents`,
//!   `fosstorrents`, `linuxtracker`), anime / East-Asian (`nyaa`, `subsplease`, `tokyotosho`,
//!   `dmhy`, `acg_rip`, `mikan`) and games (`fitgirl`, plus FOSS games via `fosstorrents`).
//!   Category-aware routing skips providers that cannot match.
//! - Recall maximizers: multi-page **Deep Search**, punctuation-folded query variants with adaptive
//!   zero-hit fallback, BEP-9 base32 BTIH decoding (32-char hashes are no longer dropped),
//!   direct magnet / info-hash lookups, and one transient-failure retry per request.
//! - Precision: token/phrase relevance scoring (`relevance` 0..=100) feeding the default
//!   `relevance` (Best Match) ranking, so wider nets do not bury the right swarm.
//! - Native Rust Torznab XML/JSON client compatible with user-hosted Prowlarr and Jackett endpoints.
//! - Sandboxed BYO Cardigann v11/v12 YAML indexer interpreter.
//! - BTIH 40-char info-hash normalizer, cross-engine deduplicator, open UDP/HTTP tracker booster,
//!   quality badge extractor (`4K`, `1080p`, `HDR`, `x265`, etc.), malware spoof detector, and
//!   composite swarm health scorer (`0..=100`).
//! - Routes all outbound HTTP requests strictly over the bound VPN interface (`IP_BOUND_IF`) when
//!   active or a per-indexer / global SOCKS5/HTTP proxy.

use std::{
    collections::{HashMap, HashSet},
    future::Future,
    sync::LazyLock,
    time::{Duration, Instant},
};

use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, NaiveDate, NaiveDateTime};
use dashmap::DashMap;
use parking_lot::RwLock;
use quick_xml::{events::Event, Reader};
use rand::RngCore;
use regex::Regex;
use serde::{Deserialize, Serialize};

const PUBLIC_TRACKERS: &[&str] = &[
    "udp://tracker.opentrackr.org:1337/announce",
    "udp://open.stealth.si:80/announce",
    "udp://tracker.torrent.eu.org:451/announce",
    "udp://open.demonii.com:1337/announce",
    "udp://exodus.desync.com:6969/announce",
    "udp://tracker.openbittorrent.com:6969/announce",
    "udp://explodie.org:6969/announce",
    "udp://tracker.cyberia.is:6969/announce",
    "udp://opentracker.io:6969/announce",
    "http://tracker.opentrackr.org:1337/announce",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SearchCategory {
    #[default]
    All,
    Video,
    Audio,
    Software,
    Games,
    Anime,
    Books,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuiltinProviderConfig {
    pub id: String,
    pub name: String,
    pub enabled: bool,
}

/// `(id, display name)` of every built-in provider, in radar display order.
const BUILTIN_PROVIDER_CATALOG: &[(&str, &str)] = &[
    ("knaben", "Knaben Meta-Index"),
    ("bitsearch", "Bitsearch"),
    ("torrents_csv", "Torrents-CSV"),
    ("apibay", "ApiBay"),
    ("nyaa", "Nyaa"),
    ("archive_org", "Internet Archive"),
    ("academic_torrents", "Academic Torrents"),
    ("fosstorrents", "FOSS Torrents"),
    ("linuxtracker", "LinuxTracker"),
    ("subsplease", "SubsPlease"),
    ("tokyotosho", "Tokyo Toshokan"),
    ("dmhy", "DMHY"),
    ("acg_rip", "ACG.RIP"),
    ("mikan", "Mikan"),
    ("fitgirl", "FitGirl Repacks"),
];

pub fn default_builtin_providers() -> Vec<BuiltinProviderConfig> {
    BUILTIN_PROVIDER_CATALOG
        .iter()
        .map(|(id, name)| BuiltinProviderConfig {
            id: (*id).to_string(),
            name: (*name).to_string(),
            enabled: true,
        })
        .collect()
}

/// Upgrades a persisted provider list: keeps the user's enable/disable choices for known engines,
/// drops engines that no longer exist, refreshes display names, and appends newly shipped engines
/// (enabled) so existing installs pick up new providers without resetting their settings.
pub fn reconcile_builtin_providers(saved: &[BuiltinProviderConfig]) -> Vec<BuiltinProviderConfig> {
    let saved_enabled: HashMap<&str, bool> =
        saved.iter().map(|p| (p.id.as_str(), p.enabled)).collect();
    BUILTIN_PROVIDER_CATALOG
        .iter()
        .map(|(id, name)| BuiltinProviderConfig {
            id: (*id).to_string(),
            name: (*name).to_string(),
            enabled: saved_enabled.get(id).copied().unwrap_or(true),
        })
        .collect()
}

/// Category-aware routing: skips niche providers that structurally cannot match the category
/// (e.g. anime trackers for `Software`), saving requests and latency without losing recall.
pub fn provider_supports_category(provider_id: &str, category: SearchCategory) -> bool {
    use SearchCategory::*;
    match provider_id {
        "subsplease" | "dmhy" | "acg_rip" | "mikan" => matches!(category, All | Anime | Video),
        "tokyotosho" => matches!(category, All | Anime | Video | Audio | Books),
        "fitgirl" => matches!(category, All | Games | Software),
        "academic_torrents" => matches!(category, All | Books | Video | Software),
        "fosstorrents" => matches!(category, All | Games | Software),
        "linuxtracker" => matches!(category, All | Software),
        _ => true,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SearchQueryRequest {
    pub query: String,
    #[serde(default)]
    pub category: SearchCategory,
    #[serde(default)]
    pub sort_by: Option<String>,
    #[serde(default)]
    pub min_seeders: Option<u32>,
    #[serde(default)]
    pub limit_per_provider: Option<usize>,
    /// Deep Search: multi-page fetches, longer timeouts and parallel query variants.
    #[serde(default)]
    pub deep: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderSearchStat {
    pub provider_id: String,
    pub provider_name: String,
    pub ok: bool,
    pub result_count: usize,
    pub elapsed_ms: u64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResponse {
    pub query: String,
    pub category: SearchCategory,
    pub total_raw_hits: usize,
    pub elapsed_ms: u64,
    pub cached: bool,
    pub items: Vec<SearchResultItem>,
    pub provider_stats: Vec<ProviderSearchStat>,
    #[serde(default)]
    pub deep: bool,
    /// Query strings actually sent upstream (original + folded variants).
    #[serde(default)]
    pub query_variants: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SearchStreamEvent {
    Batch {
        provider_stat: ProviderSearchStat,
        provider_stats: Vec<ProviderSearchStat>,
        items: Vec<SearchResultItem>,
        total_raw_hits: usize,
        elapsed_ms: u64,
    },
    SwarmEnriched {
        items: Vec<SearchResultItem>,
        elapsed_ms: u64,
    },
    Done {
        response: SearchResponse,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TorznabIndexerConfig {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub api_key: String,
    pub enabled: bool,
    pub proxy_url: Option<String>,
    pub categories: Vec<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CardigannSummary {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub links: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CardigannYamlDefinition {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub links: Vec<String>,
    pub search: CardigannSearchBlock,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CardigannSearchBlock {
    #[serde(default)]
    pub paths: Vec<CardigannPath>,
    #[serde(default)]
    pub inputs: HashMap<String, String>,
    #[serde(default)]
    pub headers: HashMap<String, serde_yaml::Value>,
    #[serde(default)]
    pub rows: Option<CardigannRowSelector>,
    #[serde(default)]
    pub fields: HashMap<String, CardigannFieldSelector>,
    #[serde(default)]
    pub response: Option<CardigannResponseBlock>,
    #[serde(default)]
    pub selectors: Option<CardigannSelectorsBlock>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CardigannResponseBlock {
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    #[serde(rename = "noResultsMessage", default)]
    pub no_results_message: Option<String>,
    #[serde(default)]
    pub rows: Option<CardigannRowSelector>,
    #[serde(default)]
    pub fields: HashMap<String, CardigannFieldSelector>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CardigannSelectorsBlock {
    #[serde(default)]
    pub rows: Option<CardigannRowSelector>,
    #[serde(default)]
    pub fields: HashMap<String, CardigannFieldSelector>,
}

impl CardigannSearchBlock {
    fn effective_rows(&self) -> Option<&CardigannRowSelector> {
        self.rows
            .as_ref()
            .or_else(|| self.response.as_ref().and_then(|r| r.rows.as_ref()))
            .or_else(|| self.selectors.as_ref().and_then(|s| s.rows.as_ref()))
    }

    fn effective_fields(&self) -> &HashMap<String, CardigannFieldSelector> {
        if !self.fields.is_empty() {
            &self.fields
        } else if let Some(ref resp) = self.response {
            if !resp.fields.is_empty() {
                return &resp.fields;
            }
            if let Some(ref sel) = self.selectors {
                return &sel.fields;
            }
            &resp.fields
        } else if let Some(ref sel) = self.selectors {
            &sel.fields
        } else {
            &self.fields
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CardigannPath {
    pub path: String,
    #[serde(default)]
    pub method: Option<String>,
    #[serde(default)]
    pub inputs: HashMap<String, String>,
    #[serde(default)]
    pub response: Option<CardigannResponseType>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CardigannResponseType {
    #[serde(rename = "type")]
    pub kind: String, // "json" | "xml" | "html"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CardigannRowSelector {
    pub selector: String,
    #[serde(default)]
    pub after: Option<usize>,
    #[serde(default)]
    pub filters: Vec<CardigannFilter>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CardigannFilter {
    pub name: String,
    #[serde(default)]
    pub args: Option<serde_yaml::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CardigannFieldSelector {
    #[serde(default)]
    pub selector: Option<String>,
    #[serde(default)]
    pub attribute: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub remove: Option<String>,
    #[serde(default)]
    pub filters: Vec<CardigannFilter>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SearchResultItem {
    pub indexer_id: String,
    pub indexer_name: String,
    pub title: String,
    pub download_url: String,
    pub magnet_url: Option<String>,
    pub info_hash: Option<String>,
    pub size_bytes: u64,
    pub seeders: u32,
    pub leechers: u32,
    pub publish_date: Option<String>,
    pub category: Option<String>,
    pub details_url: Option<String>,
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default)]
    pub verified: bool,
    #[serde(default)]
    pub suspicious: bool,
    #[serde(default)]
    pub health_score: u8,
    #[serde(default)]
    pub quality_tags: Vec<String>,
    #[serde(default)]
    pub created_unix: Option<i64>,
    /// 0..=100 title-vs-query relevance (token coverage + phrase bonus).
    #[serde(default)]
    pub relevance: u8,
    /// True when the source feed omits live peer counts (e.g. RSS-only feeds prior to UDP scrape).
    #[serde(default)]
    pub swarm_stats_unknown: bool,
    /// Optional uploader / release-group handle reported by upstream indexers (e.g. ApiBay `username`).
    #[serde(default)]
    pub uploader: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct HttpPoolKey {
    bound_interface: Option<String>,
    proxy_url: Option<String>,
    timeout_secs: u64,
}

#[derive(Debug, Clone)]
struct CircuitState {
    consecutive_failures: u32,
    open_until: Option<Instant>,
    last_error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CatalogEntry {
    pub item: SearchResultItem,
    pub folded_title: String,
    pub folded_desc: String,
    pub is_game: bool,
}

#[derive(Debug, Clone)]
struct CachedCatalogState {
    fetched_at: Instant,
    ttl: Duration,
    etag: Option<String>,
    entries: std::sync::Arc<Vec<CatalogEntry>>,
}

/// Reusable connection-pooled HTTP client cache + per-provider circuit breaker + catalog cache.
/// Eliminates cold DNS/TCP/TLS handshakes across searches while respecting VPN Sentinel binding.
#[derive(Default)]
pub struct SearchHttpPool {
    clients: RwLock<Vec<(HttpPoolKey, reqwest::Client)>>,
    breakers: DashMap<String, CircuitState>,
    catalogs: DashMap<String, CachedCatalogState>,
    catalog_locks: DashMap<String, std::sync::Arc<tokio::sync::Mutex<()>>>,
}

impl SearchHttpPool {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn client_for(
        &self,
        bound_interface: Option<&str>,
        proxy_url: Option<&str>,
        timeout_secs: u64,
    ) -> Result<reqwest::Client> {
        let key = HttpPoolKey {
            bound_interface: bound_interface.map(str::to_string),
            proxy_url: proxy_url.filter(|s| !s.trim().is_empty()).map(str::to_string),
            timeout_secs,
        };
        {
            let guard = self.clients.read();
            if let Some((_, c)) = guard.iter().find(|(k, _)| *k == key) {
                return Ok(c.clone());
            }
        }
        let client = build_bound_http_client(
            key.bound_interface.as_deref(),
            key.proxy_url.as_deref(),
            timeout_secs,
        )?;
        let mut guard = self.clients.write();
        if let Some((_, c)) = guard.iter().find(|(k, _)| *k == key) {
            return Ok(c.clone());
        }
        if guard.len() >= 8 {
            guard.remove(0);
        }
        guard.push((key, client.clone()));
        Ok(client)
    }

    /// Returns `Ok(())` if the provider may be queried, or `Err(cooldown_reason)` if its circuit is open.
    pub fn allow_provider(&self, provider_id: &str) -> Result<(), String> {
        let Some(state) = self.breakers.get(provider_id) else {
            return Ok(());
        };
        if let Some(until) = state.open_until {
            let now = Instant::now();
            if now < until {
                let rem = until.saturating_duration_since(now).as_secs().max(1);
                return Err(format!(
                    "Cooldown {}s ({})",
                    rem,
                    state.last_error.as_deref().unwrap_or("repeated failures")
                ));
            }
        }
        Ok(())
    }

    pub fn record_outcome(&self, provider_id: &str, ok: bool, err: Option<&str>) {
        let mut entry = self
            .breakers
            .entry(provider_id.to_string())
            .or_insert(CircuitState {
                consecutive_failures: 0,
                open_until: None,
                last_error: None,
            });
        if ok {
            entry.consecutive_failures = 0;
            entry.open_until = None;
            entry.last_error = None;
        } else {
            entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
            entry.last_error = err.map(str::to_string);
            if entry.consecutive_failures >= 3 {
                let shift = (entry.consecutive_failures - 3).min(3);
                let cooldown_secs = (60u64 << shift).min(600);
                entry.open_until = Some(Instant::now() + Duration::from_secs(cooldown_secs));
            }
        }
    }

    pub fn reset_provider(&self, provider_id: &str) {
        self.breakers.remove(provider_id);
    }

    pub fn clear_clients(&self) {
        self.clients.write().clear();
    }

    #[allow(clippy::too_many_arguments)]
    async fn get_or_fetch_catalog<F>(
        &self,
        catalog_id: &str,
        client: &reqwest::Client,
        url: &str,
        label: &str,
        ttl: Duration,
        max_bytes: usize,
        parse: F,
    ) -> Result<std::sync::Arc<Vec<CatalogEntry>>>
    where
        F: FnOnce(&str) -> Result<Vec<CatalogEntry>>,
    {
        if let Some(entry) = self.catalogs.get(catalog_id) {
            if entry.fetched_at.elapsed() < entry.ttl {
                return Ok(entry.entries.clone());
            }
        }

        let lock = self
            .catalog_locks
            .entry(catalog_id.to_string())
            .or_insert_with(|| std::sync::Arc::new(tokio::sync::Mutex::new(())))
            .clone();
        let _guard = lock.lock().await;

        let prev_etag = if let Some(entry) = self.catalogs.get(catalog_id) {
            if entry.fetched_at.elapsed() < entry.ttl {
                return Ok(entry.entries.clone());
            }
            entry.etag.clone()
        } else {
            None
        };

        let mut rb = client.get(url);
        if let Some(ref etag) = prev_etag {
            rb = rb.header(reqwest::header::IF_NONE_MATCH, etag);
        }

        match fetch_text_with_options(rb, label, max_bytes, prev_etag.is_some()).await {
            Ok(FetchOutcome::NotModified) => {
                if let Some(mut entry) = self.catalogs.get_mut(catalog_id) {
                    entry.fetched_at = Instant::now();
                    return Ok(entry.entries.clone());
                }
                bail!("{label}: unexpected 304 Not Modified without cached catalog")
            }
            Ok(FetchOutcome::Body { body, etag }) => {
                let parsed = std::sync::Arc::new(parse(&body)?);
                self.catalogs.insert(
                    catalog_id.to_string(),
                    CachedCatalogState {
                        fetched_at: Instant::now(),
                        ttl,
                        etag,
                        entries: parsed.clone(),
                    },
                );
                Ok(parsed)
            }
            Err(e) => {
                if let Some(entry) = self.catalogs.get(catalog_id) {
                    return Ok(entry.entries.clone());
                }
                Err(e)
            }
        }
    }
}

fn build_bound_http_client(
    bound_interface: Option<&str>,
    proxy_url: Option<&str>,
    timeout_secs: u64,
) -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .connect_timeout(Duration::from_secs(timeout_secs.clamp(2, 5)))
        .pool_max_idle_per_host(12)
        .pool_idle_timeout(Duration::from_secs(90))
        .user_agent("Slipstream/1.0.0");

    if let Some(p) = proxy_url.filter(|s| !s.trim().is_empty()) {
        builder = builder.proxy(reqwest::Proxy::all(p).context("invalid search proxy URL")?);
    } else {
        #[cfg(not(windows))]
        if let Some(iface) = bound_interface {
            builder = builder.interface(iface);
        }
    }

    Ok(builder.build()?)
}

/// Decodes an RFC 4648 base32 BTIH (32 chars, used by many anime trackers) into 40-char hex.
fn base32_btih_to_hex(token: &str) -> Option<String> {
    if token.len() != 32 {
        return None;
    }
    let mut bits: u64 = 0;
    let mut nbits = 0u32;
    let mut out = Vec::with_capacity(20);
    for c in token.bytes() {
        let v = match c.to_ascii_uppercase() {
            b @ b'A'..=b'Z' => b - b'A',
            b @ b'2'..=b'7' => b - b'2' + 26,
            _ => return None,
        } as u64;
        bits = (bits << 5) | v;
        nbits += 5;
        if nbits >= 8 {
            nbits -= 8;
            out.push(((bits >> nbits) & 0xff) as u8);
        }
    }
    (out.len() == 20).then(|| hex::encode(out))
}

/// Accepts a 40-char hex or 32-char base32 BTIH and returns lowercase hex (rejecting all-zero).
fn normalize_btih_token(token: &str) -> Option<String> {
    let t = token.trim();
    let hex = if t.len() == 40 && t.chars().all(|c| c.is_ascii_hexdigit()) {
        t.to_ascii_lowercase()
    } else {
        base32_btih_to_hex(t)?
    };
    (!hex.chars().all(|c| c == '0')).then_some(hex)
}

/// Returns the raw `xt=urn:btih:<token>` token of a magnet URI (hex or base32, original case).
fn magnet_btih_token(magnet: &str) -> Option<&str> {
    let idx = magnet.to_ascii_lowercase().find("urn:btih:")?;
    let after = &magnet[idx + 9..];
    let end = after
        .find(|c: char| !c.is_ascii_alphanumeric())
        .unwrap_or(after.len());
    Some(&after[..end])
}

/// Normalizes a hex/base32 BTIH or extracts it from a `magnet:?xt=urn:btih:...` URI.
pub fn normalize_btih(raw_hash: Option<&str>, magnet_or_dl: Option<&str>) -> Option<String> {
    if let Some(ih) = raw_hash.and_then(normalize_btih_token) {
        return Some(ih);
    }
    magnet_or_dl
        .and_then(magnet_btih_token)
        .and_then(normalize_btih_token)
}

/// If the user pasted a magnet URI or a bare 40-hex / 32-base32 info-hash, returns the hex BTIH.
pub fn detect_direct_btih(query: &str) -> Option<String> {
    let q = query.trim();
    if q.to_ascii_lowercase().starts_with("magnet:") {
        return normalize_btih(None, Some(q));
    }
    if q.contains(char::is_whitespace) {
        return None;
    }
    normalize_btih_token(q)
}

/// Builds a tracker-boosted magnet link for rapid DHT + UDP tracker metadata resolution.
/// Base32 `xt` tokens in an existing magnet are rewritten to canonical hex.
pub fn build_boosted_magnet(info_hash: &str, title: &str, existing_magnet: Option<&str>) -> String {
    let mut base = if let Some(m) = existing_magnet.filter(|s| s.starts_with("magnet:")) {
        match magnet_btih_token(m) {
            Some(tok) if tok.len() != 40 => m.replacen(tok, info_hash, 1),
            _ => m.to_string(),
        }
    } else {
        format!(
            "magnet:?xt=urn:btih:{}&dn={}",
            info_hash,
            urlencoding::encode(title)
        )
    };

    for tr in PUBLIC_TRACKERS {
        let encoded_tr = urlencoding::encode(tr);
        if !base.contains(tr) && !base.contains(encoded_tr.as_ref()) {
            base.push_str("&tr=");
            base.push_str(&encoded_tr);
        }
    }
    base
}

/// Extracts standardized quality, codec, and architecture tags from a release title.
pub fn extract_quality_tags(title: &str) -> Vec<String> {
    let lower = title.to_ascii_lowercase();
    let mut tags = Vec::new();

    if lower.contains("2160p") || lower.contains("4k") || lower.contains("uhd") {
        tags.push("4K".to_string());
    } else if lower.contains("1080p") {
        tags.push("1080p".to_string());
    } else if lower.contains("720p") {
        tags.push("720p".to_string());
    }

    if lower.contains("hdr") {
        tags.push("HDR".to_string());
    }
    if lower.contains("dovi") || lower.contains("dolby vision") || lower.contains(".dv.") {
        tags.push("DV".to_string());
    }
    if lower.contains("x265") || lower.contains("h265") || lower.contains("h.265") || lower.contains("hevc") {
        tags.push("x265".to_string());
    }
    if lower.contains("remux") {
        tags.push("REMUX".to_string());
    }
    if lower.contains("flac") || lower.contains("lossless") {
        tags.push("FLAC".to_string());
    }
    if lower.contains("arm64") || lower.contains("aarch64") || lower.contains("apple silicon") {
        tags.push("ARM64".to_string());
    }

    tags
}

/// Detects double-extension media/document malware spoofing (e.g. `Movie.2026.1080p.mkv.exe`).
pub fn is_title_suspicious_spoof(title: &str) -> bool {
    let lower = title.trim().to_ascii_lowercase();
    let spoof_suffixes = [
        ".mkv.exe", ".mp4.exe", ".avi.exe", ".mov.exe", ".mp3.exe", ".pdf.exe",
        ".mkv.scr", ".mp4.scr", ".mkv.msi", ".mp4.msi", ".mp4.bat", ".mkv.cmd",
        ".mkv.lnk", ".mp4.lnk", ".mp4.iso", ".mkv.dmg", ".mp4.pkg",
    ];
    spoof_suffixes.iter().any(|s| lower.ends_with(s))
}

/// Computes a 0..=100 composite swarm health score (`0` if flagged suspicious).
pub fn compute_health_score(
    seeders: u32,
    leechers: u32,
    source_count: usize,
    verified: bool,
    suspicious: bool,
) -> u8 {
    if suspicious {
        return 0;
    }
    if seeders == 0 {
        return if leechers > 0 { 8 } else { 2 };
    }
    // Log-scaled base score from seeders: 1 -> ~14, 10 -> ~42, 50 -> ~64, 200 -> ~80, 1000+ -> 86
    let seed_score = ((seeders as f64 + 1.0).ln() * 13.5).min(82.0);
    let ratio_bonus = if seeders >= leechers.saturating_mul(2) {
        6.0
    } else if seeders >= leechers {
        3.0
    } else {
        0.0
    };
    let corroboration_bonus = ((source_count.saturating_sub(1)) as f64 * 4.0).min(8.0);
    let verified_bonus = if verified { 6.0 } else { 0.0 };

    (seed_score + ratio_bonus + corroboration_bonus + verified_bonus)
        .round()
        .clamp(1.0, 100.0) as u8
}

/// Extended health score that avoids penalizing feeds whose RSS/API omits peer counts.
pub fn compute_health_score_ext(
    seeders: u32,
    leechers: u32,
    source_count: usize,
    verified: bool,
    suspicious: bool,
    swarm_stats_unknown: bool,
) -> u8 {
    if suspicious {
        return 0;
    }
    if seeders == 0 && swarm_stats_unknown {
        let base = if verified { 40u8 } else { 22u8 };
        let corroboration = ((source_count.saturating_sub(1)) as u8 * 4).min(8);
        return (base + corroboration).min(100);
    }
    compute_health_score(seeders, leechers, source_count, verified, suspicious)
}

static SIZE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(\d[\d,]*(?:\.\d+)?)\s*([kmgt]i?b|bytes?|b)?\b").unwrap()
});

/// Parses human-readable byte sizes (e.g. `"1.5 GiB"`, `"624.0 MiB"`, `"45.04MB"`, `"840 KB"`).
pub fn parse_human_size_bytes(s: &str) -> u64 {
    let Some(cap) = SIZE_RE.captures(s.trim()) else {
        return 0;
    };
    let Ok(val) = cap[1].replace(',', "").parse::<f64>() else {
        return 0;
    };
    let unit = cap
        .get(2)
        .map(|u| u.as_str().to_ascii_lowercase())
        .unwrap_or_default();
    let mult: f64 = match unit.as_str() {
        "tib" | "tb" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        "gib" | "gb" => 1024.0 * 1024.0 * 1024.0,
        "mib" | "mb" => 1024.0 * 1024.0,
        "kib" | "kb" => 1024.0,
        _ => 1.0,
    };
    (val * mult) as u64
}

fn parse_iso_or_rfc2822_unix(s: &str) -> Option<i64> {
    let s = s.trim();
    DateTime::parse_from_rfc3339(s)
        .or_else(|_| DateTime::parse_from_rfc2822(s))
        .map(|dt| dt.timestamp())
        .ok()
        .or_else(|| {
            // Zone-less ISO timestamps (e.g. Mikan `2026-10-17T23:42:00`) are treated as UTC.
            NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f")
                .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S"))
                .ok()
                .map(|n| n.and_utc().timestamp())
        })
}

// ============================================================================
// Recall & Precision Primitives: query variants, relevance, retrying fetch, pagination
// ============================================================================

/// Lowercases and folds punctuation to spaces (apostrophes are dropped: `Ocean's` -> `oceans`),
/// so `Spider-Man: No Way Home` and `Spider.Man.No.Way.Home` normalize identically.
pub fn fold_search_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c == '\'' || c == '\u{2019}' || c == '`' {
            continue;
        }
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else {
            out.push(' ');
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Upstream query variants: the user's query as typed, plus a punctuation-folded form when it
/// differs (many indexes tokenize `Spider-Man` and `Spider Man` differently).
pub fn build_query_variants(query: &str) -> Vec<String> {
    let original = query.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut variants = vec![original.clone()];
    let folded = fold_search_text(&original);
    if !folded.is_empty() && folded != original.to_lowercase() {
        variants.push(folded);
    }
    variants
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF)
}

/// 0..=100 relevance of a release title against the query: whole-token coverage (partial credit
/// for substring hits, which also covers CJK titles without word boundaries) plus a phrase bonus.
pub fn compute_relevance(query: &str, title: &str) -> u8 {
    let q = fold_search_text(query);
    let t = fold_search_text(title);
    let q_tokens: Vec<&str> = {
        let mut seen = HashSet::new();
        q.split(' ').filter(|w| !w.is_empty() && seen.insert(*w)).collect()
    };
    if q_tokens.is_empty() {
        return 50;
    }
    if t.is_empty() {
        return 0;
    }
    let t_tokens: HashSet<&str> = t.split(' ').collect();
    let t_compact: String = t.chars().filter(|c| *c != ' ').collect();
    let mut credit = 0.0f64;
    for tok in &q_tokens {
        if t_tokens.contains(tok) {
            credit += 1.0;
        } else if (tok.chars().count() >= 3 || tok.chars().any(is_cjk)) && t_compact.contains(tok) {
            credit += 0.6;
        }
    }
    let coverage = credit / q_tokens.len() as f64;
    let phrase_bonus = if q_tokens.len() > 1 && format!(" {t} ").contains(&format!(" {q} ")) {
        15.0
    } else if q_tokens.len() == 1 && coverage >= 1.0 {
        15.0
    } else {
        0.0
    };
    (coverage * 85.0 + phrase_bonus).round().clamp(0.0, 100.0) as u8
}

/// Composite Best-Match score: relevance dominates, swarm health breaks ties.
pub fn best_match_score(item: &SearchResultItem) -> f64 {
    item.relevance as f64 * 0.65 + item.health_score as f64 * 0.35
}

const MAX_SEARCH_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_CATALOG_RESPONSE_BYTES: usize = 10 * 1024 * 1024;

enum FetchOutcome {
    Body { body: String, etag: Option<String> },
    NotModified,
}

async fn fetch_text_with_options(
    rb: reqwest::RequestBuilder,
    label: &str,
    max_bytes: usize,
    allow_not_modified: bool,
) -> Result<FetchOutcome> {
    let mut attempt = 0u8;
    loop {
        let req = rb
            .try_clone()
            .ok_or_else(|| anyhow!("{label}: request not cloneable"))?;
        let retryable = match req.send().await {
            Ok(resp) => {
                let st = resp.status();
                if allow_not_modified && st == reqwest::StatusCode::NOT_MODIFIED {
                    return Ok(FetchOutcome::NotModified);
                }
                if st.is_success() {
                    if resp
                        .content_length()
                        .is_some_and(|len| len as usize > max_bytes)
                    {
                        bail!("{label}: response exceeds {} MiB safety cap", max_bytes / (1024 * 1024));
                    }
                    let etag = resp
                        .headers()
                        .get(reqwest::header::ETAG)
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_string);
                    let bytes = resp.bytes().await?;
                    if bytes.len() > max_bytes {
                        bail!("{label}: response exceeds {} MiB safety cap", max_bytes / (1024 * 1024));
                    }
                    let body = String::from_utf8_lossy(&bytes).into_owned();
                    if body.contains("<title>Just a moment...</title>")
                        || body.contains("<title>Attention Required! | Cloudflare</title>")
                        || body.contains("cf-chl-")
                    {
                        bail!("{label} is behind an anti-bot challenge (unreachable from this network)");
                    }
                    return Ok(FetchOutcome::Body { body, etag });
                }
                if st.as_u16() == 429 || st.is_server_error() {
                    anyhow!("{label} HTTP {st}")
                } else {
                    bail!("{label} HTTP {st}");
                }
            }
            Err(e) if e.is_connect() || e.is_timeout() => anyhow!("{label}: {e}"),
            Err(e) => bail!("{label}: {e}"),
        };
        if attempt >= 1 {
            return Err(retryable);
        }
        attempt += 1;
        tokio::time::sleep(Duration::from_millis(350)).await;
    }
}

/// Sends a request and returns the body (capped at 4 MiB), retrying once (after 350 ms) on
/// connect/timeout errors, HTTP 429, and 5xx. Anti-bot interstitials fail fast without retry.
async fn fetch_text(rb: reqwest::RequestBuilder, label: &str) -> Result<String> {
    match fetch_text_with_options(rb, label, MAX_SEARCH_RESPONSE_BYTES, false).await? {
        FetchOutcome::Body { body, .. } => Ok(body),
        FetchOutcome::NotModified => bail!("{label}: unexpected 304 Not Modified"),
    }
}

/// Fetches `pages` pages concurrently. Partial success wins: later-page failures (end of results,
/// throttling) are ignored as long as at least one page answered.
async fn fetch_pages<F, Fut>(pages: usize, fetch: F) -> Result<Vec<SearchResultItem>>
where
    F: Fn(usize) -> Fut,
    Fut: Future<Output = Result<Vec<SearchResultItem>>>,
{
    let results = futures::future::join_all((0..pages.max(1)).map(&fetch)).await;
    let mut out = Vec::new();
    let mut first_err = None;
    let mut any_ok = false;
    for r in results {
        match r {
            Ok(items) => {
                any_ok = true;
                out.extend(items);
            }
            Err(e) => {
                first_err.get_or_insert(e);
            }
        }
    }
    match (any_ok, first_err) {
        (false, Some(e)) => Err(e),
        _ => Ok(out),
    }
}

/// Per-request fetch depth. Normal mode is a single wide page; Deep Search walks extra pages.
#[derive(Debug, Clone, Copy)]
pub struct FetchPlan {
    pub deep: bool,
    /// Hard cap on results kept per provider per query variant.
    pub cap: usize,
}

impl FetchPlan {
    fn pages(&self, normal: usize, deep: usize) -> usize {
        if self.deep {
            deep
        } else {
            normal
        }
    }
}

fn finalize_item(mut item: SearchResultItem) -> SearchResultItem {
    let norm_hash = normalize_btih(
        item.info_hash.as_deref(),
        item.magnet_url
            .as_deref()
            .or(Some(item.download_url.as_str())),
    );
    if let Some(ref ih) = norm_hash {
        let boosted = build_boosted_magnet(ih, &item.title, item.magnet_url.as_deref());
        item.magnet_url = Some(boosted.clone());
        if item.download_url.is_empty() || item.download_url.starts_with("magnet:") {
            item.download_url = boosted;
        }
    }
    item.info_hash = norm_hash;
    if item.sources.is_empty() {
        item.sources.push(item.indexer_name.clone());
    }
    if item.quality_tags.is_empty() {
        item.quality_tags = extract_quality_tags(&item.title);
    }
    if is_title_suspicious_spoof(&item.title) {
        item.suspicious = true;
    }
    if item.created_unix.is_none() {
        if let Some(ref pd) = item.publish_date {
            item.created_unix = parse_iso_or_rfc2822_unix(pd);
        }
    }
    item.health_score = compute_health_score_ext(
        item.seeders,
        item.leechers,
        item.sources.len(),
        item.verified,
        item.suspicious,
        item.swarm_stats_unknown,
    );
    item
}

// ============================================================================
// Built-In Fast Free Public Providers (Knaben, Bitsearch, Torrents-CSV, ApiBay, Nyaa, Archive.org)
// ============================================================================

pub fn parse_knaben_json(body: &str) -> Result<Vec<SearchResultItem>> {
    let root: serde_json::Value = serde_json::from_str(body)?;
    let Some(hits) = root.get("hits").and_then(|v| v.as_array()) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(hits.len());
    for h in hits {
        let title = h
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .trim()
            .to_string();
        if title.is_empty() {
            continue;
        }
        let raw_hash = h.get("hash").and_then(|v| v.as_str());
        let raw_magnet = h.get("magnetUrl").and_then(|v| v.as_str());
        let raw_link = h
            .get("link")
            .and_then(|v| v.as_str())
            .filter(|s| s.starts_with("http"));
        let norm_ih = normalize_btih(raw_hash, raw_magnet);
        if norm_ih.is_none() && raw_link.is_none() {
            continue;
        }

        let size_bytes = h.get("bytes").and_then(|v| v.as_u64()).unwrap_or(0);
        let seeders_db = h.get("seeders").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let seeders_live = h.get("liveSeeders").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let seeders = seeders_db.max(seeders_live);

        let leechers = h
            .get("livePeers")
            .and_then(|v| v.as_u64())
            .or_else(|| h.get("peers").and_then(|v| v.as_u64()))
            .unwrap_or(0) as u32;

        let tracker = h
            .get("tracker")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty());
        let indexer_name = match tracker {
            Some(t) => format!("Knaben • {}", t),
            None => "Knaben".to_string(),
        };
        let virus_score = h
            .get("virusDetection")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let publish_date = h
            .get("date")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let category = h
            .get("category")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let details_url = h
            .get("details")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        // Hash-less hits (private-tracker style) are kept as direct `.torrent` downloads.
        let boosted = norm_ih
            .as_ref()
            .map(|ih| build_boosted_magnet(ih, &title, raw_magnet));
        let download_url = boosted
            .clone()
            .or_else(|| raw_link.map(str::to_string))
            .unwrap_or_default();
        out.push(finalize_item(SearchResultItem {
            indexer_id: "knaben".to_string(),
            indexer_name,
            title,
            download_url,
            magnet_url: boosted,
            info_hash: norm_ih,
            size_bytes,
            seeders,
            leechers,
            publish_date,
            category,
            details_url,
            sources: Vec::new(),
            verified: false,
            suspicious: virus_score >= 0.70,
            ..Default::default()
        }));
    }
    Ok(out)
}

pub async fn query_knaben(
    client: &reqwest::Client,
    query: &str,
    category: SearchCategory,
    plan: FetchPlan,
) -> Result<Vec<SearchResultItem>> {
    let cats: Option<Vec<u32>> = match category {
        SearchCategory::All => None,
        SearchCategory::Video => Some(vec![2_000_000, 3_000_000]),
        SearchCategory::Audio => Some(vec![1_000_000]),
        SearchCategory::Software => Some(vec![4_000_000]),
        SearchCategory::Games => Some(vec![4_001_000, 7_000_000, 8_000_000]),
        SearchCategory::Anime => Some(vec![6_000_000]),
        SearchCategory::Books => Some(vec![9_000_000, 9_001_000, 10_000_000]),
    };
    // Knaben serves up to 300 hits per request; Deep Search walks `from` offsets.
    const PAGE: usize = 300;
    let page_size = plan.cap.min(PAGE);
    let hash_lookup = detect_direct_btih(query);

    fetch_pages(plan.pages(1, 3), |page| {
        let mut payload = serde_json::json!({
            "query": hash_lookup.as_deref().unwrap_or(query),
            "size": page_size,
            "from": page * page_size,
            "order_by": "seeders",
            "order_direction": "desc",
            "hide_unsafe": true,
            "hide_xxx": true,
        });
        if hash_lookup.is_some() {
            payload["search_field"] = serde_json::json!("hash");
        }
        if let Some(ref c) = cats {
            payload["categories"] = serde_json::json!(c);
        }
        let rb = client.post("https://api.knaben.org/v1").json(&payload);
        async move { parse_knaben_json(&fetch_text(rb, "Knaben").await?) }
    })
    .await
}

pub fn parse_bitsearch_json(body: &str) -> Result<Vec<SearchResultItem>> {
    let root: serde_json::Value = serde_json::from_str(body)?;
    let Some(results) = root.get("results").and_then(|v| v.as_array()) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(results.len());
    for r in results {
        let cat_id = r.get("category").and_then(|v| v.as_u64()).unwrap_or(0);
        if cat_id == 10 {
            continue; // Skip adult category 10
        }
        let title = r
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .trim()
            .to_string();
        let raw_hash = r.get("infohash").and_then(|v| v.as_str());
        let Some(ih) = normalize_btih(raw_hash, None) else {
            continue;
        };
        if title.is_empty() {
            continue;
        }
        let size_bytes = r.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
        let seeders = r.get("seeders").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let leechers = r.get("leechers").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let verified = r.get("verified").and_then(|v| v.as_bool()).unwrap_or(false);
        let publish_date = r
            .get("createdAt")
            .and_then(|v| v.as_str())
            .or_else(|| r.get("updatedAt").and_then(|v| v.as_str()))
            .map(|s| s.to_string());
        let cat_label = match cat_id {
            2 => Some("Movies".to_string()),
            3 => Some("TV".to_string()),
            4 => Some("Anime".to_string()),
            5 => Some("Software".to_string()),
            6 => Some("Games".to_string()),
            7 | 8 => Some("Audio".to_string()),
            9 => Some("Books".to_string()),
            _ => r
                .get("category")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
        };

        let boosted = build_boosted_magnet(&ih, &title, None);
        out.push(finalize_item(SearchResultItem {
            indexer_id: "bitsearch".to_string(),
            indexer_name: "Bitsearch".to_string(),
            title,
            download_url: boosted.clone(),
            magnet_url: Some(boosted),
            info_hash: Some(ih),
            size_bytes,
            seeders,
            leechers,
            publish_date,
            category: cat_label,
            details_url: None,
            sources: Vec::new(),
            verified,
            ..Default::default()
        }));
    }
    Ok(out)
}

pub async fn query_bitsearch(
    client: &reqwest::Client,
    query: &str,
    category: SearchCategory,
    plan: FetchPlan,
) -> Result<Vec<SearchResultItem>> {
    let cat_param = match category {
        SearchCategory::Anime => Some("4"),
        SearchCategory::Software => Some("5"),
        SearchCategory::Games => Some("6"),
        SearchCategory::Audio => Some("7"),
        SearchCategory::Books => Some("9"),
        SearchCategory::All | SearchCategory::Video => None,
    };
    let per_page = plan.cap.min(100);
    let effective_q = detect_direct_btih(query);
    let q_str = effective_q.as_deref().unwrap_or(query);

    let mut items = fetch_pages(plan.pages(1, 3), |page| {
        let mut url = url::Url::parse("https://bitsearch.eu/api/v1/search").expect("static url");
        {
            let mut qp = url.query_pairs_mut();
            qp.append_pair("q", q_str);
            qp.append_pair("sort", "seeders");
            qp.append_pair("limit", &per_page.to_string());
            qp.append_pair("page", &(page + 1).to_string());
            if let Some(c) = cat_param {
                qp.append_pair("category", c);
            }
        }
        let rb = client.get(url);
        async move { parse_bitsearch_json(&fetch_text(rb, "Bitsearch").await?) }
    })
    .await?;
    if category == SearchCategory::Video {
        items.retain(|i| {
            matches!(
                i.category.as_deref(),
                Some("Movies") | Some("TV") | Some("Anime") | None
            )
        });
    }
    Ok(items)
}

pub fn parse_torrents_csv_json(body: &str) -> Result<Vec<SearchResultItem>> {
    let root: serde_json::Value = serde_json::from_str(body)?;
    let Some(arr) = root.get("torrents").and_then(|v| v.as_array()) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(arr.len());
    for r in arr {
        let title = r
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .trim()
            .to_string();
        let raw_hash = r.get("infohash").and_then(|v| v.as_str());
        let Some(ih) = normalize_btih(raw_hash, None) else {
            continue;
        };
        if title.is_empty() {
            continue;
        }
        let size_bytes = r.get("size_bytes").and_then(|v| v.as_u64()).unwrap_or(0);
        let seeders = r.get("seeders").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let leechers = r.get("leechers").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let created_unix = r.get("created_unix").and_then(|v| v.as_i64());

        let boosted = build_boosted_magnet(&ih, &title, None);
        out.push(finalize_item(SearchResultItem {
            indexer_id: "torrents_csv".to_string(),
            indexer_name: "Torrents-CSV".to_string(),
            title,
            download_url: boosted.clone(),
            magnet_url: Some(boosted),
            info_hash: Some(ih),
            size_bytes,
            seeders,
            leechers,
            publish_date: None,
            category: None,
            details_url: None,
            sources: Vec::new(),
            verified: false,
            suspicious: false,
            health_score: 0,
            quality_tags: Vec::new(),
            created_unix,
            ..Default::default()
        }));
    }
    Ok(out)
}

/// Torrents-CSV serves up to 100 rows per call and paginates with an opaque `next` -> `after` cursor.
/// Normal mode fetches 1 wide batch (up to 80 rows); Deep Search walks up to 5 pages.
pub async fn query_torrents_csv(
    client: &reqwest::Client,
    query: &str,
    plan: FetchPlan,
) -> Result<Vec<SearchResultItem>> {
    let mut out = Vec::new();
    let mut after: Option<u64> = None;
    let batch_size = if plan.deep {
        100
    } else {
        plan.cap.clamp(25, 100)
    };
    for page in 0..plan.pages(1, 5) {
        let mut url = url::Url::parse("https://torrents-csv.com/service/search")?;
        {
            let mut qp = url.query_pairs_mut();
            qp.append_pair("q", query);
            qp.append_pair("size", &batch_size.to_string());
            if let Some(a) = after {
                qp.append_pair("after", &a.to_string());
            }
        }
        let body = match fetch_text(client.get(url), "Torrents-CSV").await {
            Ok(b) => b,
            Err(e) if page == 0 => return Err(e),
            Err(_) => break,
        };
        let batch = parse_torrents_csv_json(&body)?;
        let next = serde_json::from_str::<serde_json::Value>(&body)
            .ok()
            .and_then(|v| v.get("next").and_then(|n| n.as_u64()));
        let batch_len = batch.len();
        out.extend(batch);
        match next {
            Some(n) if batch_len >= batch_size && out.len() < plan.cap && Some(n) != after => {
                after = Some(n)
            }
            _ => break,
        }
    }
    out.truncate(plan.cap);
    Ok(out)
}

fn json_val_to_u64(v: Option<&serde_json::Value>) -> u64 {
    match v {
        Some(serde_json::Value::Number(n)) => n.as_u64().unwrap_or(0),
        Some(serde_json::Value::String(s)) => s.trim().parse::<u64>().unwrap_or(0),
        _ => 0,
    }
}

pub fn parse_apibay_json(body: &str) -> Result<Vec<SearchResultItem>> {
    let root: serde_json::Value = serde_json::from_str(body)?;
    let Some(arr) = root.as_array() else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(arr.len());
    for r in arr {
        let raw_hash = r.get("info_hash").and_then(|v| v.as_str());
        let Some(ih) = normalize_btih(raw_hash, None) else {
            continue; // Automatically rejects 0000000000000000000000000000000000000000 "No results returned"
        };
        let title = r
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .trim()
            .to_string();
        if title.is_empty() {
            continue;
        }
        let cat_num = json_val_to_u64(r.get("category"));
        if (500..600).contains(&cat_num) {
            continue; // Skip adult 5xx category
        }
        let cat_label = match cat_num / 100 {
            1 => Some("Audio".to_string()),
            2 => Some("Video".to_string()),
            3 => Some("Software".to_string()),
            4 => Some("Games".to_string()),
            6 => Some("Books".to_string()),
            _ => None,
        };

        let size_bytes = json_val_to_u64(r.get("size"));
        let seeders = json_val_to_u64(r.get("seeders")) as u32;
        let leechers = json_val_to_u64(r.get("leechers")) as u32;
        let added_unix = json_val_to_u64(r.get("added"));
        let status = r.get("status").and_then(|v| v.as_str()).unwrap_or_default();
        let verified = matches!(status, "vip" | "trusted");
        let uploader = r
            .get("username")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "Anonymous")
            .map(str::to_string);

        let boosted = build_boosted_magnet(&ih, &title, None);
        out.push(finalize_item(SearchResultItem {
            indexer_id: "apibay".to_string(),
            indexer_name: "ApiBay".to_string(),
            title,
            download_url: boosted.clone(),
            magnet_url: Some(boosted),
            info_hash: Some(ih),
            size_bytes,
            seeders,
            leechers,
            category: cat_label,
            verified,
            created_unix: (added_unix > 0).then_some(added_unix as i64),
            uploader,
            ..Default::default()
        }));
    }
    Ok(out)
}

pub async fn query_apibay(
    client: &reqwest::Client,
    query: &str,
    category: SearchCategory,
    plan: FetchPlan,
) -> Result<Vec<SearchResultItem>> {
    let mut url = url::Url::parse("https://apibay.org/q.php")?;
    {
        let mut qp = url.query_pairs_mut();
        qp.append_pair("q", query);
        let cat = match category {
            SearchCategory::Audio => "100",
            SearchCategory::Video => "200",
            SearchCategory::Software => "300",
            SearchCategory::Games => "400",
            SearchCategory::Books => "600",
            SearchCategory::All | SearchCategory::Anime => "0",
        };
        if cat != "0" {
            qp.append_pair("cat", cat);
        }
    }

    let body = fetch_text(client.get(url), "ApiBay").await?;
    let mut items = parse_apibay_json(&body)?;
    items.truncate(plan.cap);
    Ok(items)
}

/// Fetches Pirate Bay / ApiBay precompiled Top 100 feed for zero-query browsing.
pub async fn query_apibay_trending(
    client: &reqwest::Client,
    category: SearchCategory,
    cap: usize,
) -> Result<Vec<SearchResultItem>> {
    let suffix = match category {
        SearchCategory::Audio => "100",
        SearchCategory::Video => "200",
        SearchCategory::Software => "300",
        SearchCategory::Games => "400",
        SearchCategory::Books => "600",
        SearchCategory::All | SearchCategory::Anime => "recent",
    };
    let url = format!("https://apibay.org/precompiled/data_top100_{suffix}.json");
    let body = fetch_text(client.get(url), "ApiBay Top100").await?;
    let mut items = parse_apibay_json(&body)?;
    items.truncate(cap);
    Ok(items)
}

pub fn parse_nyaa_rss(xml: &str) -> Result<Vec<SearchResultItem>> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut items = Vec::new();
    let mut in_item = false;
    let mut current_tag = String::new();

    let mut title = String::new();
    let mut link = String::new();
    let mut guid = String::new();
    let mut pub_date = None;
    let mut seeders: u32 = 0;
    let mut leechers: u32 = 0;
    let mut info_hash: Option<String> = None;
    let mut category: Option<String> = None;
    let mut size_bytes: u64 = 0;
    let mut trusted = false;

    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let local = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                if local == "item" {
                    in_item = true;
                    title.clear();
                    link.clear();
                    guid.clear();
                    pub_date = None;
                    seeders = 0;
                    leechers = 0;
                    info_hash = None;
                    category = None;
                    size_bytes = 0;
                    trusted = false;
                } else if in_item {
                    current_tag = local;
                }
            }
            Ok(Event::Text(t)) => {
                if in_item {
                    let raw = String::from_utf8_lossy(&t);
                    let val = quick_xml::escape::unescape(&raw)
                        .map(|c| c.into_owned())
                        .unwrap_or_else(|_| raw.into_owned());
                    match current_tag.as_str() {
                        "title" if title.is_empty() => title = val,
                        "link" if link.is_empty() => link = val,
                        "guid" if guid.is_empty() => guid = val,
                        "pubDate" => pub_date = Some(val),
                        "seeders" => seeders = val.parse().unwrap_or(0),
                        "leechers" => leechers = val.parse().unwrap_or(0),
                        "infoHash" => info_hash = Some(val),
                        "category" => category = Some(val),
                        "size" => size_bytes = parse_human_size_bytes(&val),
                        "trusted" => trusted = val.eq_ignore_ascii_case("yes"),
                        _ => {}
                    }
                }
            }
            Ok(Event::End(e)) => {
                let local = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                if local == "item" && in_item {
                    in_item = false;
                    let norm_ih = normalize_btih(info_hash.as_deref(), None);
                    let magnet = norm_ih
                        .as_ref()
                        .map(|ih| build_boosted_magnet(ih, &title, None));
                    let dl = magnet.clone().unwrap_or_else(|| link.clone());
                    if !title.is_empty() && !dl.is_empty() {
                        items.push(finalize_item(SearchResultItem {
                            indexer_id: "nyaa".to_string(),
                            indexer_name: "Nyaa".to_string(),
                            title: title.clone(),
                            download_url: dl,
                            magnet_url: magnet,
                            info_hash: norm_ih,
                            size_bytes,
                            seeders,
                            leechers,
                            publish_date: pub_date.take(),
                            category: category.take(),
                            details_url: (!guid.is_empty()).then(|| guid.clone()),
                            sources: Vec::new(),
                            verified: trusted,
                            ..Default::default()
                        }));
                    }
                }
                current_tag.clear();
            }
            Ok(Event::Eof) => break,
            Err(e) => bail!("Nyaa RSS XML parse error: {}", e),
            _ => {}
        }
        buf.clear();
    }
    Ok(items)
}

pub async fn query_nyaa(
    client: &reqwest::Client,
    query: &str,
    category: SearchCategory,
    plan: FetchPlan,
) -> Result<Vec<SearchResultItem>> {
    let cat = match category {
        SearchCategory::Anime => "1_0",
        SearchCategory::Audio => "2_0",
        SearchCategory::Books => "3_0",
        SearchCategory::Video => "4_0",
        SearchCategory::Software | SearchCategory::Games => "6_0",
        SearchCategory::All => "0_0",
    };
    // Nyaa RSS returns 75 rows per page, sorted by seeders when `s=seeders&o=desc`.
    let mut items = fetch_pages(plan.pages(1, 3), |page| {
        let mut url = url::Url::parse("https://nyaa.si/").expect("static url");
        {
            let mut qp = url.query_pairs_mut();
            qp.append_pair("page", "rss");
            qp.append_pair("q", query);
            qp.append_pair("s", "seeders");
            qp.append_pair("o", "desc");
            if cat != "0_0" {
                qp.append_pair("c", cat);
            }
            if page > 0 {
                qp.append_pair("p", &(page + 1).to_string());
            }
        }
        let rb = client.get(url);
        async move { parse_nyaa_rss(&fetch_text(rb, "Nyaa").await?) }
    })
    .await?;
    items.sort_by(|a, b| b.seeders.cmp(&a.seeders));
    items.truncate(plan.cap);
    Ok(items)
}

pub fn parse_archive_org_json(body: &str) -> Result<Vec<SearchResultItem>> {
    let root: serde_json::Value = serde_json::from_str(body)?;
    let Some(docs) = root
        .get("response")
        .and_then(|r| r.get("docs"))
        .and_then(|d| d.as_array())
    else {
        return Ok(Vec::new());
    };

    let mut out = Vec::with_capacity(docs.len());
    for d in docs {
        let title = match d.get("title") {
            Some(serde_json::Value::String(s)) => s.trim().to_string(),
            Some(serde_json::Value::Array(a)) => a
                .first()
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .trim()
                .to_string(),
            _ => String::new(),
        };
        let btih_raw = match d.get("btih") {
            Some(serde_json::Value::String(s)) => Some(s.as_str()),
            Some(serde_json::Value::Array(a)) => a.first().and_then(|v| v.as_str()),
            _ => None,
        };
        let identifier = d
            .get("identifier")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        let norm_ih = normalize_btih(btih_raw, None);
        // Prefer Archive.org's direct `_archive.torrent` URL over a synthetic magnet: it carries
        // full file metadata (eliminating BEP-9 magnet-resolution stalls) plus Archive.org's own
        // `bt1/bt2.archive.org` trackers. `finalize_item` still populates `magnet_url` as fallback.
        let torrent_url = (!identifier.is_empty()).then(|| {
            format!(
                "https://archive.org/download/{}/{}_archive.torrent",
                identifier, identifier
            )
        });

        let magnet = norm_ih
            .as_ref()
            .map(|ih| build_boosted_magnet(ih, &title, None));
        let Some(dl) = torrent_url.or_else(|| magnet.clone()) else {
            continue;
        };

        let size_bytes = json_val_to_u64(d.get("item_size"));
        let downloads = json_val_to_u64(d.get("downloads"));
        // Archive.org reports HTTP download counts rather than live BitTorrent peer counts;
        // keep the estimate conservative so low-swarm items do not appear heavily seeded.
        let estimated_seeders = (downloads / 5000).clamp(1, 5) as u32;
        let mediatype = d
            .get("mediatype")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let pub_date = d
            .get("publicdate")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let details_url =
            (!identifier.is_empty()).then(|| format!("https://archive.org/details/{}", identifier));

        out.push(finalize_item(SearchResultItem {
            indexer_id: "archive_org".to_string(),
            indexer_name: "Internet Archive".to_string(),
            title,
            download_url: dl,
            magnet_url: magnet,
            info_hash: norm_ih,
            size_bytes,
            seeders: estimated_seeders,
            leechers: 0,
            publish_date: pub_date,
            category: mediatype,
            details_url,
            sources: Vec::new(),
            verified: true,
            ..Default::default()
        }));
    }
    Ok(out)
}

pub async fn query_archive_org(
    client: &reqwest::Client,
    query: &str,
    category: SearchCategory,
    plan: FetchPlan,
) -> Result<Vec<SearchResultItem>> {
    let media_clause = match category {
        SearchCategory::Video | SearchCategory::Anime => " AND mediatype:movies",
        SearchCategory::Audio => " AND (mediatype:audio OR mediatype:etree)",
        SearchCategory::Software | SearchCategory::Games => " AND mediatype:software",
        SearchCategory::Books => " AND (mediatype:texts OR collection:librivoxaudio)",
        SearchCategory::All => "",
    };
    // Folding strips Lucene metacharacters (`:` `"` `(` `-` ...) that would break the query.
    let safe_query = fold_search_text(query);
    if safe_query.is_empty() {
        return Ok(Vec::new());
    }
    let q_expr = format!("({}) AND format:\"Archive BitTorrent\"{}", safe_query, media_clause);

    let fetches: Vec<(Option<&'static str>, usize, usize)> = if plan.deep {
        vec![
            (None, 1, plan.cap.min(100)),
            (None, 2, plan.cap.min(100)),
            (Some("downloads desc"), 1, plan.cap.min(100)),
        ]
    } else {
        vec![(None, 1, plan.cap.min(60))]
    };

    let mut set_results = futures::future::join_all(fetches.into_iter().map(|(sort, page, rows)| {
        let mut url = url::Url::parse("https://archive.org/advancedsearch.php").expect("static url");
        {
            let mut qp = url.query_pairs_mut();
            qp.append_pair("q", &q_expr);
            for field in [
                "identifier",
                "title",
                "btih",
                "item_size",
                "mediatype",
                "publicdate",
                "downloads",
            ] {
                qp.append_pair("fl[]", field);
            }
            if let Some(s) = sort {
                qp.append_pair("sort[]", s);
            }
            if page > 1 {
                qp.append_pair("page", &page.to_string());
            }
            qp.append_pair("rows", &rows.to_string());
            qp.append_pair("output", "json");
        }
        let rb = client.get(url);
        async move { parse_archive_org_json(&fetch_text(rb, "Archive.org").await?) }
    }))
    .await;

    let mut out = Vec::new();
    let mut seen_urls = HashSet::new();
    let mut first_err = None;
    let mut any_ok = false;
    for res in set_results.drain(..) {
        match res {
            Ok(batch) => {
                any_ok = true;
                for item in batch {
                    let key = item
                        .info_hash
                        .clone()
                        .unwrap_or_else(|| item.download_url.clone());
                    if seen_urls.insert(key) {
                        out.push(item);
                    }
                }
            }
            Err(e) => {
                first_err.get_or_insert(e);
            }
        }
    }
    if !any_ok {
        if let Some(e) = first_err {
            return Err(e);
        }
    }
    out.truncate(plan.cap);
    Ok(out)
}

// ============================================================================
// Additional Built-In Free Public Providers (SubsPlease, Tokyo Toshokan, DMHY, ACG.RIP, Mikan, FitGirl)
// ============================================================================

fn extract_magnet_param(magnet: &str, key: &str) -> Option<String> {
    let parsed = url::Url::parse(magnet).ok()?;
    for (k, v) in parsed.query_pairs() {
        if k.eq_ignore_ascii_case(key) && !v.is_empty() {
            return Some(v.into_owned());
        }
    }
    None
}

fn unescape_xml_entities(s: &str) -> String {
    quick_xml::escape::unescape(s)
        .map(|c| c.into_owned())
        .unwrap_or_else(|_| s.to_string())
}

static MAGNET_IN_HTML_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)(magnet:\?xt=urn:btih:[^"'<\s]+)"#).unwrap());
static TT_SIZE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)Size:\s*([^<\r\n]+)").unwrap());
static TT_AUTH_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)Authorized:\s*([^<\r\n]+)").unwrap());
static FITGIRL_SIZE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?is)(?:Repack|Original)\s+Size:\s*(?:<[^>]+>\s*)*([^<\r\n]+)").unwrap()
});
static HEX40_STEM_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b([0-9a-f]{40})\b").unwrap());

pub fn parse_subsplease_json(body: &str) -> Result<Vec<SearchResultItem>> {
    let root: serde_json::Value = serde_json::from_str(body)?;
    // SubsPlease returns `[]` when there are zero hits and an object keyed by release otherwise.
    let Some(map) = root.as_object() else {
        return Ok(Vec::new());
    };

    let mut out = Vec::new();
    for entry in map.values() {
        let show = entry
            .get("show")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .trim();
        let episode = entry
            .get("episode")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .trim();
        let release_date = entry
            .get("release_date")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let Some(downloads) = entry.get("downloads").and_then(|v| v.as_array()) else {
            continue;
        };

        for dl_obj in downloads {
            let Some(raw_magnet) = dl_obj.get("magnet").and_then(|v| v.as_str()) else {
                continue;
            };
            let Some(ih) = normalize_btih(None, Some(raw_magnet)) else {
                continue;
            };
            let res = dl_obj
                .get("res")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .trim();

            let title = extract_magnet_param(raw_magnet, "dn")
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| match (show.is_empty(), episode.is_empty(), res.is_empty()) {
                    (false, false, false) => format!("[SubsPlease] {show} - {episode} ({res}p)"),
                    (false, false, true) => format!("[SubsPlease] {show} - {episode}"),
                    _ => format!("[SubsPlease] {ih}"),
                });
            let size_bytes = extract_magnet_param(raw_magnet, "xl")
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            let boosted = build_boosted_magnet(&ih, &title, Some(raw_magnet));

            out.push(finalize_item(SearchResultItem {
                indexer_id: "subsplease".to_string(),
                indexer_name: "SubsPlease".to_string(),
                title,
                download_url: boosted.clone(),
                magnet_url: Some(boosted),
                info_hash: Some(ih),
                size_bytes,
                publish_date: release_date.clone(),
                category: Some("Anime".to_string()),
                details_url: Some("https://subsplease.org/".to_string()),
                verified: true,
                swarm_stats_unknown: true,
                ..Default::default()
            }));
        }
    }
    Ok(out)
}

pub async fn query_subsplease(
    client: &reqwest::Client,
    query: &str,
    plan: FetchPlan,
) -> Result<Vec<SearchResultItem>> {
    let mut url = url::Url::parse("https://subsplease.org/api/")?;
    {
        let mut qp = url.query_pairs_mut();
        qp.append_pair("f", "search");
        qp.append_pair("tz", "UTC");
        qp.append_pair("s", query);
    }
    let body = fetch_text(client.get(url), "SubsPlease").await?;
    let mut items = parse_subsplease_json(&body)?;
    items.truncate(plan.cap);
    Ok(items)
}

pub fn parse_tokyotosho_rss(xml: &str) -> Result<Vec<SearchResultItem>> {
    let trimmed = xml.trim();
    // tokyotosho.info/rss.php omits the <rss><channel> prologue on 0-hit queries
    // and emits only orphaned closing tags (`</channel>\n</rss>`).
    if trimmed.is_empty()
        || (trimmed.starts_with("</channel>") && !trimmed.contains("<item"))
    {
        return Ok(Vec::new());
    }

    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut items = Vec::new();
    let mut in_item = false;
    let mut current_tag = String::new();

    let mut title = String::new();
    let mut link = String::new();
    let mut guid = String::new();
    let mut description = String::new();
    let mut pub_date: Option<String> = None;
    let mut category: Option<String> = None;

    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let local = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                if local == "item" {
                    in_item = true;
                    title.clear();
                    link.clear();
                    guid.clear();
                    description.clear();
                    pub_date = None;
                    category = None;
                } else if in_item {
                    current_tag = local;
                }
            }
            Ok(Event::Text(t)) => {
                if in_item {
                    let raw = String::from_utf8_lossy(&t);
                    let val = unescape_xml_entities(&raw);
                    match current_tag.as_str() {
                        "title" if title.is_empty() => title = val,
                        "link" if link.is_empty() => link = val,
                        "guid" if guid.is_empty() => guid = val,
                        "description" => description.push_str(&val),
                        "pubDate" if pub_date.is_none() => pub_date = Some(val),
                        "category" if category.is_none() => category = Some(val),
                        _ => {}
                    }
                }
            }
            Ok(Event::CData(c)) => {
                if in_item {
                    let val = String::from_utf8_lossy(&c).into_owned();
                    match current_tag.as_str() {
                        "title" if title.is_empty() => title = val,
                        "link" if link.is_empty() => link = val,
                        "guid" if guid.is_empty() => guid = val,
                        "description" => description.push_str(&val),
                        "category" if category.is_none() => category = Some(val),
                        _ => {}
                    }
                }
            }
            Ok(Event::End(e)) => {
                let local = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                if local == "item" && in_item {
                    in_item = false;
                    let is_adult = category
                        .as_deref()
                        .map(|c| c.to_ascii_lowercase().contains("hentai"))
                        .unwrap_or(false);
                    if !is_adult {
                        let raw_magnet = MAGNET_IN_HTML_RE
                            .captures(&description)
                            .map(|c| unescape_xml_entities(&c[1]));
                        let norm_ih = normalize_btih(None, raw_magnet.as_deref());
                        let boosted_magnet = norm_ih.as_ref().map(|ih| {
                            build_boosted_magnet(ih, &title, raw_magnet.as_deref())
                        });
                        let dl = boosted_magnet
                            .clone()
                            .or_else(|| (!link.is_empty()).then(|| link.clone()))
                            .unwrap_or_default();
                        let size_bytes = TT_SIZE_RE
                            .captures(&description)
                            .map(|c| parse_human_size_bytes(&c[1]))
                            .unwrap_or(0);
                        let verified = TT_AUTH_RE
                            .captures(&description)
                            .map(|c| {
                                let v = c[1].trim().to_ascii_lowercase();
                                v == "yes" || v == "trusted"
                            })
                            .unwrap_or(false);

                        if !title.is_empty() && !dl.is_empty() {
                            items.push(finalize_item(SearchResultItem {
                                indexer_id: "tokyotosho".to_string(),
                                indexer_name: "Tokyo Toshokan".to_string(),
                                title: title.clone(),
                                download_url: dl,
                                magnet_url: boosted_magnet,
                                info_hash: norm_ih,
                                size_bytes,
                                publish_date: pub_date.take(),
                                category: category.take(),
                                details_url: (!guid.is_empty()).then(|| guid.clone()),
                                verified,
                                swarm_stats_unknown: true,
                                ..Default::default()
                            }));
                        }
                    }
                }
                current_tag.clear();
            }
            Ok(Event::Eof) => break,
            Err(e) => bail!("Tokyo Toshokan RSS parse error: {}", e),
            _ => {}
        }
        buf.clear();
    }
    Ok(items)
}

pub async fn query_tokyotosho(
    client: &reqwest::Client,
    query: &str,
    plan: FetchPlan,
) -> Result<Vec<SearchResultItem>> {
    let mut url = url::Url::parse("https://www.tokyotosho.info/rss.php")?;
    url.query_pairs_mut().append_pair("terms", query);
    let xml = fetch_text(client.get(url), "Tokyo Toshokan").await?;
    let mut items = parse_tokyotosho_rss(&xml)?;
    items.truncate(plan.cap);
    Ok(items)
}

pub fn parse_dmhy_rss(xml: &str) -> Result<Vec<SearchResultItem>> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut items = Vec::new();
    let mut in_item = false;
    let mut current_tag = String::new();

    let mut title = String::new();
    let mut link = String::new();
    let mut pub_date: Option<String> = None;
    let mut category: Option<String> = None;
    let mut enclosure_url: Option<String> = None;
    let mut enclosure_len: u64 = 0;

    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let local = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                if local == "item" {
                    in_item = true;
                    title.clear();
                    link.clear();
                    pub_date = None;
                    category = None;
                    enclosure_url = None;
                    enclosure_len = 0;
                } else if in_item {
                    if local == "enclosure" {
                        for attr in e.attributes().flatten() {
                            let k = String::from_utf8_lossy(attr.key.as_ref());
                            let v = attr.unescape_value().unwrap_or_default().into_owned();
                            if k == "url" && !v.is_empty() {
                                enclosure_url = Some(v);
                            } else if k == "length" && enclosure_len == 0 {
                                enclosure_len = v.parse().unwrap_or(0);
                            }
                        }
                    }
                    current_tag = local;
                }
            }
            Ok(Event::Empty(e)) => {
                if in_item {
                    let local = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                    if local == "enclosure" {
                        for attr in e.attributes().flatten() {
                            let k = String::from_utf8_lossy(attr.key.as_ref());
                            let v = attr.unescape_value().unwrap_or_default().into_owned();
                            if k == "url" && !v.is_empty() {
                                enclosure_url = Some(v);
                            } else if k == "length" && enclosure_len == 0 {
                                enclosure_len = v.parse().unwrap_or(0);
                            }
                        }
                    }
                }
            }
            Ok(Event::Text(t)) => {
                if in_item {
                    let raw = String::from_utf8_lossy(&t);
                    let val = unescape_xml_entities(&raw);
                    match current_tag.as_str() {
                        "title" if title.is_empty() => title = val,
                        "link" if link.is_empty() => link = val,
                        "pubDate" if pub_date.is_none() => pub_date = Some(val),
                        "category" if category.is_none() => category = Some(val),
                        _ => {}
                    }
                }
            }
            Ok(Event::CData(c)) => {
                if in_item {
                    let val = String::from_utf8_lossy(&c).into_owned();
                    match current_tag.as_str() {
                        "title" if title.is_empty() => title = val,
                        "category" if category.is_none() => category = Some(val),
                        _ => {}
                    }
                }
            }
            Ok(Event::End(e)) => {
                let local = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                if local == "item" && in_item {
                    in_item = false;
                    let norm_ih = normalize_btih(None, enclosure_url.as_deref());
                    let magnet = norm_ih.as_ref().map(|ih| {
                        build_boosted_magnet(ih, &title, enclosure_url.as_deref())
                    });
                    let dl = magnet.clone().or_else(|| enclosure_url.take()).unwrap_or_default();
                    if !title.is_empty() && !dl.is_empty() {
                        items.push(finalize_item(SearchResultItem {
                            indexer_id: "dmhy".to_string(),
                            indexer_name: "DMHY".to_string(),
                            title: title.clone(),
                            download_url: dl,
                            magnet_url: magnet,
                            info_hash: norm_ih,
                            size_bytes: enclosure_len,
                            publish_date: pub_date.take(),
                            category: category.take().or_else(|| Some("Anime".to_string())),
                            details_url: (!link.is_empty()).then(|| link.clone()),
                            swarm_stats_unknown: true,
                            ..Default::default()
                        }));
                    }
                }
                current_tag.clear();
            }
            Ok(Event::Eof) => break,
            Err(e) => bail!("DMHY RSS parse error: {}", e),
            _ => {}
        }
        buf.clear();
    }
    Ok(items)
}

pub async fn query_dmhy(
    client: &reqwest::Client,
    query: &str,
    plan: FetchPlan,
) -> Result<Vec<SearchResultItem>> {
    let mut url = url::Url::parse("https://share.dmhy.org/topics/rss/rss.xml")?;
    url.query_pairs_mut().append_pair("keyword", query);
    let xml = fetch_text(client.get(url), "DMHY").await?;
    let mut items = parse_dmhy_rss(&xml)?;
    items.truncate(plan.cap);
    Ok(items)
}

pub fn parse_acg_rip_rss(xml: &str) -> Result<Vec<SearchResultItem>> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut items = Vec::new();
    let mut in_item = false;
    let mut current_tag = String::new();

    let mut title = String::new();
    let mut link = String::new();
    let mut pub_date: Option<String> = None;
    let mut enclosure_url: Option<String> = None;
    let mut size_bytes: u64 = 0;

    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let local = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                if local == "item" {
                    in_item = true;
                    title.clear();
                    link.clear();
                    pub_date = None;
                    enclosure_url = None;
                    size_bytes = 0;
                } else if in_item {
                    if local == "enclosure" || local == "content" {
                        for attr in e.attributes().flatten() {
                            let k = String::from_utf8_lossy(attr.key.as_ref());
                            let v = attr.unescape_value().unwrap_or_default().into_owned();
                            if k == "url" && enclosure_url.is_none() && !v.is_empty() {
                                enclosure_url = Some(v);
                            } else if (k == "length" || k == "fileSize") && size_bytes == 0 {
                                size_bytes = v.parse().unwrap_or(0);
                            }
                        }
                    }
                    current_tag = local;
                }
            }
            Ok(Event::Empty(e)) => {
                if in_item {
                    let local = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                    if local == "enclosure" || local == "content" {
                        for attr in e.attributes().flatten() {
                            let k = String::from_utf8_lossy(attr.key.as_ref());
                            let v = attr.unescape_value().unwrap_or_default().into_owned();
                            if k == "url" && enclosure_url.is_none() && !v.is_empty() {
                                enclosure_url = Some(v);
                            } else if (k == "length" || k == "fileSize") && size_bytes == 0 {
                                size_bytes = v.parse().unwrap_or(0);
                            }
                        }
                    }
                }
            }
            Ok(Event::Text(t)) => {
                if in_item {
                    let raw = String::from_utf8_lossy(&t);
                    let val = unescape_xml_entities(&raw);
                    match current_tag.as_str() {
                        "title" if title.is_empty() => title = val,
                        "link" if link.is_empty() => link = val,
                        "pubDate" if pub_date.is_none() => pub_date = Some(val),
                        "contentLength" if size_bytes == 0 => {
                            size_bytes = val.trim().parse().unwrap_or(0);
                        }
                        _ => {}
                    }
                }
            }
            Ok(Event::CData(c)) => {
                if in_item && current_tag == "title" && title.is_empty() {
                    title = String::from_utf8_lossy(&c).into_owned();
                }
            }
            Ok(Event::End(e)) => {
                let local = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                if local == "item" && in_item {
                    in_item = false;
                    let dl = enclosure_url.take().unwrap_or_else(|| link.clone());
                    if !title.is_empty() && !dl.is_empty() {
                        items.push(finalize_item(SearchResultItem {
                            indexer_id: "acg_rip".to_string(),
                            indexer_name: "ACG.RIP".to_string(),
                            title: title.clone(),
                            download_url: dl,
                            size_bytes,
                            publish_date: pub_date.take(),
                            category: Some("Anime".to_string()),
                            details_url: (!link.is_empty()).then(|| link.clone()),
                            swarm_stats_unknown: true,
                            ..Default::default()
                        }));
                    }
                }
                current_tag.clear();
            }
            Ok(Event::Eof) => break,
            Err(e) => bail!("ACG.RIP RSS parse error: {}", e),
            _ => {}
        }
        buf.clear();
    }
    Ok(items)
}

pub async fn query_acg_rip(
    client: &reqwest::Client,
    query: &str,
    plan: FetchPlan,
) -> Result<Vec<SearchResultItem>> {
    let mut items = fetch_pages(plan.pages(1, 3), |page| {
        let mut url = url::Url::parse("https://acg.rip/.xml").expect("static url");
        {
            let mut qp = url.query_pairs_mut();
            qp.append_pair("term", query);
            if page > 0 {
                qp.append_pair("page", &(page + 1).to_string());
            }
        }
        let rb = client.get(url);
        async move { parse_acg_rip_rss(&fetch_text(rb, "ACG.RIP").await?) }
    })
    .await?;
    items.truncate(plan.cap);
    Ok(items)
}

pub fn parse_mikan_rss(xml: &str) -> Result<Vec<SearchResultItem>> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut items = Vec::new();
    let mut in_item = false;
    let mut current_tag = String::new();

    let mut title = String::new();
    let mut link = String::new();
    let mut pub_date: Option<String> = None;
    let mut enclosure_url: Option<String> = None;
    let mut size_bytes: u64 = 0;

    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let local = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                if local == "item" {
                    in_item = true;
                    title.clear();
                    link.clear();
                    pub_date = None;
                    enclosure_url = None;
                    size_bytes = 0;
                } else if in_item {
                    if local == "enclosure" {
                        for attr in e.attributes().flatten() {
                            let k = String::from_utf8_lossy(attr.key.as_ref());
                            let v = attr.unescape_value().unwrap_or_default().into_owned();
                            if k == "url" && !v.is_empty() {
                                enclosure_url = Some(v);
                            } else if k == "length" && size_bytes == 0 {
                                size_bytes = v.parse().unwrap_or(0);
                            }
                        }
                    }
                    current_tag = local;
                }
            }
            Ok(Event::Empty(e)) => {
                if in_item {
                    let local = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                    if local == "enclosure" {
                        for attr in e.attributes().flatten() {
                            let k = String::from_utf8_lossy(attr.key.as_ref());
                            let v = attr.unescape_value().unwrap_or_default().into_owned();
                            if k == "url" && !v.is_empty() {
                                enclosure_url = Some(v);
                            } else if k == "length" && size_bytes == 0 {
                                size_bytes = v.parse().unwrap_or(0);
                            }
                        }
                    }
                }
            }
            Ok(Event::Text(t)) => {
                if in_item {
                    let raw = String::from_utf8_lossy(&t);
                    let val = unescape_xml_entities(&raw);
                    match current_tag.as_str() {
                        "title" if title.is_empty() => title = val,
                        "link" if link.is_empty() => link = val,
                        "pubDate" if pub_date.is_none() => pub_date = Some(val),
                        "contentLength" if size_bytes == 0 => {
                            size_bytes = val.trim().parse().unwrap_or(0);
                        }
                        _ => {}
                    }
                }
            }
            Ok(Event::CData(c)) => {
                if in_item && current_tag == "title" && title.is_empty() {
                    title = String::from_utf8_lossy(&c).into_owned();
                }
            }
            Ok(Event::End(e)) => {
                let local = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                if local == "item" && in_item {
                    in_item = false;
                    let dl = enclosure_url.take().unwrap_or_default();
                    // Mikan episode URLs & `.torrent` filenames embed the exact 40-char hex BTIH.
                    let raw_hash = HEX40_STEM_RE
                        .captures(&dl)
                        .or_else(|| HEX40_STEM_RE.captures(&link))
                        .map(|c| c[1].to_string());
                    let norm_ih = normalize_btih(raw_hash.as_deref(), None);
                    if !title.is_empty() && (!dl.is_empty() || norm_ih.is_some()) {
                        items.push(finalize_item(SearchResultItem {
                            indexer_id: "mikan".to_string(),
                            indexer_name: "Mikan".to_string(),
                            title: title.clone(),
                            download_url: dl,
                            info_hash: norm_ih,
                            size_bytes,
                            publish_date: pub_date.take(),
                            category: Some("Anime".to_string()),
                            details_url: (!link.is_empty()).then(|| link.clone()),
                            swarm_stats_unknown: true,
                            ..Default::default()
                        }));
                    }
                }
                current_tag.clear();
            }
            Ok(Event::Eof) => break,
            Err(e) => bail!("Mikan RSS parse error: {}", e),
            _ => {}
        }
        buf.clear();
    }
    Ok(items)
}

pub async fn query_mikan(
    client: &reqwest::Client,
    query: &str,
    plan: FetchPlan,
) -> Result<Vec<SearchResultItem>> {
    let mut url = url::Url::parse("https://mikanani.me/RSS/Search")?;
    url.query_pairs_mut().append_pair("searchstr", query);
    let xml = fetch_text(client.get(url), "Mikan").await?;
    let mut items = parse_mikan_rss(&xml)?;
    items.truncate(plan.cap);
    Ok(items)
}

pub fn parse_fitgirl_rss(xml: &str) -> Result<Vec<SearchResultItem>> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut items = Vec::new();
    let mut in_item = false;
    let mut current_tag = String::new();

    let mut title = String::new();
    let mut link = String::new();
    let mut pub_date: Option<String> = None;
    let mut content = String::new();
    let mut description = String::new();

    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let local = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                if local == "item" {
                    in_item = true;
                    title.clear();
                    link.clear();
                    pub_date = None;
                    content.clear();
                    description.clear();
                } else if in_item {
                    current_tag = local;
                }
            }
            Ok(Event::Text(t)) => {
                if in_item {
                    let raw = String::from_utf8_lossy(&t);
                    let val = unescape_xml_entities(&raw);
                    match current_tag.as_str() {
                        "title" if title.is_empty() => title = val,
                        "link" if link.is_empty() => link = val,
                        "pubDate" if pub_date.is_none() => pub_date = Some(val),
                        "encoded" => content.push_str(&val),
                        "description" => description.push_str(&val),
                        _ => {}
                    }
                }
            }
            Ok(Event::CData(c)) => {
                if in_item {
                    let val = String::from_utf8_lossy(&c).into_owned();
                    match current_tag.as_str() {
                        "title" if title.is_empty() => title = unescape_xml_entities(&val),
                        "encoded" => content.push_str(&val),
                        "description" => description.push_str(&val),
                        _ => {}
                    }
                }
            }
            Ok(Event::End(e)) => {
                let local = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                if local == "item" && in_item {
                    in_item = false;
                    let body = if !content.is_empty() {
                        &content
                    } else {
                        &description
                    };
                    if !title.to_ascii_lowercase().starts_with("updates digest") {
                        let raw_magnet = MAGNET_IN_HTML_RE
                            .captures(body)
                            .map(|c| unescape_xml_entities(&c[1]));
                        if let Some(norm_ih) = normalize_btih(None, raw_magnet.as_deref()) {
                            let boosted =
                                build_boosted_magnet(&norm_ih, &title, raw_magnet.as_deref());
                            let size_bytes = FITGIRL_SIZE_RE
                                .captures(body)
                                .map(|c| parse_human_size_bytes(&c[1]))
                                .unwrap_or(0);
                            items.push(finalize_item(SearchResultItem {
                                indexer_id: "fitgirl".to_string(),
                                indexer_name: "FitGirl Repacks".to_string(),
                                title: title.clone(),
                                download_url: boosted.clone(),
                                magnet_url: Some(boosted),
                                info_hash: Some(norm_ih),
                                size_bytes,
                                publish_date: pub_date.take(),
                                category: Some("Games".to_string()),
                                details_url: (!link.is_empty()).then(|| link.clone()),
                                verified: true,
                                swarm_stats_unknown: true,
                                ..Default::default()
                            }));
                        }
                    }
                }
                current_tag.clear();
            }
            Ok(Event::Eof) => break,
            Err(e) => bail!("FitGirl RSS parse error: {}", e),
            _ => {}
        }
        buf.clear();
    }
    Ok(items)
}

pub async fn query_fitgirl(
    client: &reqwest::Client,
    query: &str,
    plan: FetchPlan,
) -> Result<Vec<SearchResultItem>> {
    let mut items = fetch_pages(plan.pages(1, 3), |page| {
        let mut url = url::Url::parse("https://fitgirl-repacks.site/").expect("static url");
        {
            let mut qp = url.query_pairs_mut();
            qp.append_pair("s", query);
            qp.append_pair("feed", "rss2");
            if page > 0 {
                qp.append_pair("paged", &(page + 1).to_string());
            }
        }
        let rb = client.get(url);
        async move { parse_fitgirl_rss(&fetch_text(rb, "FitGirl Repacks").await?) }
    })
    .await?;
    items.truncate(plan.cap);
    Ok(items)
}

// ============================================================================
// Legal Open-Access, Academic & FOSS Built-In Providers
// ============================================================================

const FOSS_GAME_SLUGS_FALLBACK: &[&str] = &[
    "0ad",
    "bzflag",
    "destination-sol",
    "endless-sky",
    "flightgear",
    "freeciv",
    "freecol",
    "gdevelop",
    "godot",
    "luanti",
    "minetest",
    "openrct2",
    "openttd",
    "phaser",
    "pioneer",
    "simutrans",
    "speed-dreams",
    "stigma",
    "supertux",
    "supertuxkart",
    "teeworlds",
    "terasology",
    "unvanquished",
    "urbanterror",
    "warzone2100",
    "wesnoth",
    "xonotic",
];

fn parse_academic_torrents_catalog(xml: &str) -> Result<Vec<CatalogEntry>> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut entries = Vec::new();
    let mut in_item = false;
    let mut current_tag = String::new();

    let mut title = String::new();
    let mut category: Option<String> = None;
    let mut info_hash: Option<String> = None;
    let mut link = String::new();
    let mut guid = String::new();
    let mut description = String::new();
    let mut size_bytes: u64 = 0;

    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let local = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                if local == "item" {
                    in_item = true;
                    title.clear();
                    category = None;
                    info_hash = None;
                    link.clear();
                    guid.clear();
                    description.clear();
                    size_bytes = 0;
                } else if in_item {
                    current_tag = local;
                }
            }
            Ok(Event::Text(t)) => {
                if in_item {
                    let raw = String::from_utf8_lossy(&t);
                    let val = unescape_xml_entities(&raw);
                    match current_tag.as_str() {
                        "title" if title.is_empty() => title = val,
                        "category" if category.is_none() => category = Some(val),
                        "infohash" if info_hash.is_none() => info_hash = Some(val),
                        "link" if link.is_empty() => link = val,
                        "guid" if guid.is_empty() => guid = val,
                        "description" => description.push_str(&val),
                        "size" if size_bytes == 0 => size_bytes = val.trim().parse().unwrap_or(0),
                        _ => {}
                    }
                }
            }
            Ok(Event::CData(c)) => {
                if in_item {
                    let val = String::from_utf8_lossy(&c).into_owned();
                    match current_tag.as_str() {
                        "title" if title.is_empty() => title = val,
                        "description" => description.push_str(&val),
                        _ => {}
                    }
                }
            }
            Ok(Event::End(e)) => {
                let local = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                if local == "item" && in_item {
                    in_item = false;
                    let norm_ih = normalize_btih(info_hash.as_deref(), None);
                    if !title.is_empty() {
                        if let Some(ih) = norm_ih {
                            let boosted = build_boosted_magnet(&ih, &title, None);
                            let details = if !link.is_empty() {
                                Some(link.clone())
                            } else if !guid.is_empty() {
                                Some(guid.clone())
                            } else {
                                Some(format!("https://academictorrents.com/details/{ih}"))
                            };
                            let folded_title = fold_search_text(&title);
                            let folded_desc = fold_search_text(&description);
                            let item = finalize_item(SearchResultItem {
                                indexer_id: "academic_torrents".to_string(),
                                indexer_name: "Academic Torrents".to_string(),
                                title: title.clone(),
                                download_url: boosted.clone(),
                                magnet_url: Some(boosted),
                                info_hash: Some(ih),
                                size_bytes,
                                category: category.take(),
                                details_url: details,
                                verified: true,
                                swarm_stats_unknown: true,
                                ..Default::default()
                            });
                            entries.push(CatalogEntry {
                                item,
                                folded_title,
                                folded_desc,
                                is_game: false,
                            });
                        }
                    }
                }
                current_tag.clear();
            }
            Ok(Event::Eof) => break,
            Err(e) => bail!("Academic Torrents XML parse error: {}", e),
            _ => {}
        }
        buf.clear();
    }
    Ok(entries)
}

pub fn parse_academic_torrents_xml(xml: &str) -> Result<Vec<SearchResultItem>> {
    Ok(parse_academic_torrents_catalog(xml)?
        .into_iter()
        .map(|e| e.item)
        .collect())
}

fn search_catalog_entries<F>(
    entries: &[CatalogEntry],
    query: &str,
    cap: usize,
    category_match: F,
) -> Vec<SearchResultItem>
where
    F: Fn(&CatalogEntry) -> bool,
{
    let direct_btih = detect_direct_btih(query);
    let q_folded = fold_search_text(query);
    let q_tokens: Vec<&str> = q_folded
        .split(' ')
        .filter(|w| !w.is_empty())
        .collect();
    if direct_btih.is_none() && q_tokens.is_empty() {
        return Vec::new();
    }

    let mut scored: Vec<(u16, SearchResultItem)> = Vec::new();
    for entry in entries {
        if !category_match(entry) {
            continue;
        }
        if let Some(ref ih) = direct_btih {
            if entry.item.info_hash.as_deref() == Some(ih.as_str()) {
                let mut item = entry.item.clone();
                item.relevance = 100;
                scored.push((200, item));
            }
            continue;
        }

        let title_hits_all = q_tokens
            .iter()
            .all(|tok| entry.folded_title.contains(tok));
        let combined_hits_all = title_hits_all
            || q_tokens
                .iter()
                .all(|tok| entry.folded_title.contains(tok) || entry.folded_desc.contains(tok));
        if !combined_hits_all {
            continue;
        }

        let title_rel = compute_relevance(query, &entry.item.title) as u16;
        let desc_bonus = if !title_hits_all { 10 } else { 40 };
        let rank = title_rel * 2 + desc_bonus;
        let mut item = entry.item.clone();
        item.relevance = (title_rel as u8).max(if title_hits_all { 60 } else { 35 });
        scored.push((rank, item));
    }

    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.created_unix.unwrap_or(0).cmp(&a.1.created_unix.unwrap_or(0)))
            .then_with(|| b.1.size_bytes.cmp(&a.1.size_bytes))
    });
    scored.truncate(cap);
    scored.into_iter().map(|(_, item)| item).collect()
}

pub async fn query_academic_torrents_with_pool(
    pool: &SearchHttpPool,
    client: &reqwest::Client,
    query: &str,
    category: SearchCategory,
    plan: FetchPlan,
) -> Result<Vec<SearchResultItem>> {
    let entries = match tokio::time::timeout(
        Duration::from_secs(9),
        pool.get_or_fetch_catalog(
            "academic_torrents_db",
            client,
            "https://academictorrents.com/database.xml",
            "Academic Torrents",
            Duration::from_secs(6 * 3600),
            MAX_CATALOG_RESPONSE_BYTES,
            parse_academic_torrents_catalog,
        ),
    )
    .await
    {
        Ok(Ok(c)) => c,
        _ => {
            pool.get_or_fetch_catalog(
                "academic_torrents_rss",
                client,
                "https://academictorrents.com/rss.xml",
                "Academic Torrents RSS",
                Duration::from_secs(1800),
                MAX_SEARCH_RESPONSE_BYTES,
                parse_academic_torrents_catalog,
            )
            .await?
        }
    };

    Ok(search_catalog_entries(&entries, query, plan.cap, |entry| {
        let cat = entry
            .item
            .category
            .as_deref()
            .unwrap_or_default()
            .to_ascii_lowercase();
        match category {
            SearchCategory::All => true,
            SearchCategory::Books => cat.is_empty() || cat.contains("paper") || cat.contains("course"),
            SearchCategory::Video => cat.contains("course"),
            SearchCategory::Software => cat.contains("dataset"),
            _ => false,
        }
    }))
}

pub fn parse_fosstorrents_game_markers(xml: &str) -> (HashSet<String>, Vec<String>) {
    let mut slugs = HashSet::new();
    let mut names = Vec::new();
    for s in FOSS_GAME_SLUGS_FALLBACK {
        slugs.insert((*s).to_string());
    }

    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut in_item = false;
    let mut current_tag = String::new();
    let mut title = String::new();
    let mut link = String::new();
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let local = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                if local == "item" {
                    in_item = true;
                    title.clear();
                    link.clear();
                } else if in_item {
                    current_tag = local;
                }
            }
            Ok(Event::Text(t)) => {
                if in_item {
                    let val = unescape_xml_entities(&String::from_utf8_lossy(&t));
                    match current_tag.as_str() {
                        "title" if title.is_empty() => title = val,
                        "link" if link.is_empty() => link = val,
                        _ => {}
                    }
                }
            }
            Ok(Event::End(e)) => {
                let local = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                if local == "item" && in_item {
                    in_item = false;
                    if let Some(rest) = link.split("/games/").nth(1) {
                        if let Some(slug) = rest.split('/').next() {
                            let s = slug.trim().to_ascii_lowercase();
                            if !s.is_empty() {
                                slugs.insert(s);
                            }
                        }
                    }
                    let clean_name = title
                        .trim()
                        .strip_prefix("[Game] -")
                        .unwrap_or(&title)
                        .trim();
                    let folded = fold_search_text(clean_name);
                    if !folded.is_empty() && !names.contains(&folded) {
                        names.push(folded);
                    }
                }
                current_tag.clear();
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    (slugs, names)
}

fn parse_fosstorrents_catalog(
    xml: &str,
    game_slugs: &HashSet<String>,
    game_names: &[String],
) -> Result<Vec<CatalogEntry>> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut entries = Vec::new();
    let mut in_item = false;
    let mut current_tag = String::new();

    let mut title = String::new();
    let mut description = String::new();
    let mut link = String::new();
    let mut pub_date: Option<String> = None;

    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let local = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                if local == "item" {
                    in_item = true;
                    title.clear();
                    description.clear();
                    link.clear();
                    pub_date = None;
                } else if in_item {
                    current_tag = local;
                }
            }
            Ok(Event::Text(t)) => {
                if in_item {
                    let val = unescape_xml_entities(&String::from_utf8_lossy(&t));
                    match current_tag.as_str() {
                        "title" if title.is_empty() => title = val,
                        "description" => description.push_str(&val),
                        "link" if link.is_empty() => link = val,
                        "pubDate" if pub_date.is_none() => pub_date = Some(val),
                        _ => {}
                    }
                }
            }
            Ok(Event::End(e)) => {
                let local = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                if local == "item" && in_item {
                    in_item = false;
                    if !title.is_empty() && !link.is_empty() {
                        let slug = description
                            .strip_prefix("Torrent for ")
                            .and_then(|rest| rest.split(" - ").next())
                            .map(|s| s.trim().to_ascii_lowercase());
                        let folded_title = fold_search_text(&title);
                        let is_game = slug
                            .as_deref()
                            .is_some_and(|s| game_slugs.contains(s))
                            || game_names.iter().any(|gn| {
                                !gn.is_empty()
                                    && (folded_title == *gn || folded_title.starts_with(&format!("{gn} ")))
                            });
                        let cat_label = if is_game { "Games" } else { "Software" };
                        let folded_desc = fold_search_text(&description);
                        let item = finalize_item(SearchResultItem {
                            indexer_id: "fosstorrents".to_string(),
                            indexer_name: "FOSS Torrents".to_string(),
                            title: title.clone(),
                            download_url: link.clone(),
                            publish_date: pub_date.take(),
                            category: Some(cat_label.to_string()),
                            details_url: Some("https://fosstorrents.com/".to_string()),
                            verified: true,
                            swarm_stats_unknown: true,
                            ..Default::default()
                        });
                        entries.push(CatalogEntry {
                            item,
                            folded_title,
                            folded_desc,
                            is_game,
                        });
                    }
                }
                current_tag.clear();
            }
            Ok(Event::Eof) => break,
            Err(e) => bail!("FOSS Torrents RSS parse error: {}", e),
            _ => {}
        }
        buf.clear();
    }
    Ok(entries)
}

pub fn parse_fosstorrents_rss(
    xml: &str,
    game_slugs: &HashSet<String>,
) -> Result<Vec<SearchResultItem>> {
    Ok(parse_fosstorrents_catalog(xml, game_slugs, &[])?
        .into_iter()
        .map(|e| e.item)
        .collect())
}

pub async fn query_fosstorrents_with_pool(
    pool: &SearchHttpPool,
    client: &reqwest::Client,
    query: &str,
    category: SearchCategory,
    plan: FetchPlan,
) -> Result<Vec<SearchResultItem>> {
    // Fast path: if the parsed catalog is still fresh, do zero network I/O.
    if let Some(cached) = pool.catalogs.get("fosstorrents_all") {
        if cached.fetched_at.elapsed() < cached.ttl {
            let entries = cached.entries.clone();
            drop(cached);
            return Ok(search_catalog_entries(&entries, query, plan.cap, |entry| {
                match category {
                    SearchCategory::All => true,
                    SearchCategory::Games => entry.is_game,
                    SearchCategory::Software => !entry.is_game,
                    _ => false,
                }
            }));
        }
    }

    // Cold/expired: fetch game.xml and torrents.xml concurrently so total latency is max(), not sum().
    let game_fut = fetch_text(
        client.get("https://fosstorrents.com/feed/game.xml"),
        "FOSS Torrents Games",
    );
    let torrents_fut = fetch_text_with_options(
        client.get("https://fosstorrents.com/feed/torrents.xml"),
        "FOSS Torrents",
        MAX_SEARCH_RESPONSE_BYTES,
        false,
    );
    let (game_res, torrents_res) = tokio::join!(game_fut, torrents_fut);

    let (game_slugs, game_names) = match game_res {
        Ok(xml) => parse_fosstorrents_game_markers(&xml),
        Err(_) => (
            FOSS_GAME_SLUGS_FALLBACK
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            Vec::new(),
        ),
    };

    let entries = match torrents_res {
        Ok(FetchOutcome::Body { body, etag }) => {
            let parsed = std::sync::Arc::new(parse_fosstorrents_catalog(
                &body,
                &game_slugs,
                &game_names,
            )?);
            pool.catalogs.insert(
                "fosstorrents_all".to_string(),
                CachedCatalogState {
                    fetched_at: Instant::now(),
                    ttl: Duration::from_secs(1800),
                    etag,
                    entries: parsed.clone(),
                },
            );
            parsed
        }
        Ok(FetchOutcome::NotModified) => bail!("FOSS Torrents: unexpected 304 Not Modified"),
        Err(e) => {
            if let Some(cached) = pool.catalogs.get("fosstorrents_all") {
                cached.entries.clone()
            } else {
                return Err(e);
            }
        }
    };

    Ok(search_catalog_entries(&entries, query, plan.cap, |entry| {
        match category {
            SearchCategory::All => true,
            SearchCategory::Games => entry.is_game,
            SearchCategory::Software => !entry.is_game,
            _ => false,
        }
    }))
}

pub fn parse_linuxtracker_html(html: &str) -> Vec<SearchResultItem> {
    let Ok(tr_sel) = scraper::Selector::parse("tr") else {
        return Vec::new();
    };
    let Ok(name_sel) = scraper::Selector::parse("a.torrent-name") else {
        return Vec::new();
    };
    let Ok(cat_sel) = scraper::Selector::parse(".category-badge") else {
        return Vec::new();
    };
    let Ok(muted_sel) = scraper::Selector::parse("td.muted-cell") else {
        return Vec::new();
    };
    let Ok(seeds_sel) = scraper::Selector::parse("td.seeds strong") else {
        return Vec::new();
    };
    let Ok(leeches_sel) = scraper::Selector::parse("td.leeches strong") else {
        return Vec::new();
    };

    let doc = scraper::Html::parse_document(html);
    let mut out = Vec::new();
    for row in doc.select(&tr_sel) {
        let Some(name_el) = row.select(&name_sel).next() else {
            continue;
        };
        let title = name_el
            .text()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let Some(href) = name_el.value().attr("href") else {
            continue;
        };
        let Some(ih) = HEX40_STEM_RE
            .captures(href)
            .and_then(|c| normalize_btih(Some(&c[1]), None))
        else {
            continue;
        };
        if title.is_empty() {
            continue;
        }

        let category = row
            .select(&cat_sel)
            .next()
            .map(|e| e.text().collect::<String>().trim().to_string())
            .filter(|s| !s.is_empty());

        let mut muted_cells = row
            .select(&muted_sel)
            .map(|e| e.text().collect::<String>().trim().to_string());
        let publish_date = muted_cells.next().filter(|s| !s.is_empty());
        let created_unix = publish_date
            .as_deref()
            .and_then(|s| NaiveDate::parse_from_str(s, "%b %d, %Y").ok())
            .and_then(|d| d.and_hms_opt(0, 0, 0))
            .map(|dt| dt.and_utc().timestamp());
        let size_bytes = muted_cells
            .next()
            .map(|s| parse_human_size_bytes(&s))
            .unwrap_or(0);

        let seeders = row
            .select(&seeds_sel)
            .next()
            .and_then(|e| e.text().collect::<String>().replace(',', "").trim().parse::<u32>().ok())
            .unwrap_or(0);
        let leechers = row
            .select(&leeches_sel)
            .next()
            .and_then(|e| e.text().collect::<String>().replace(',', "").trim().parse::<u32>().ok())
            .unwrap_or(0);

        let dl_torrent = format!("https://rss.linuxtracker.org/download/{ih}.torrent");
        let boosted = build_boosted_magnet(&ih, &title, None);
        let details_url = Some(resolve_relative_url("https://linuxtracker.org", href));

        out.push(finalize_item(SearchResultItem {
            indexer_id: "linuxtracker".to_string(),
            indexer_name: "LinuxTracker".to_string(),
            title,
            download_url: dl_torrent,
            magnet_url: Some(boosted),
            info_hash: Some(ih),
            size_bytes,
            seeders,
            leechers,
            publish_date,
            category,
            details_url,
            verified: true,
            created_unix,
            ..Default::default()
        }));
    }
    out
}

pub async fn query_linuxtracker(
    client: &reqwest::Client,
    query: &str,
    plan: FetchPlan,
) -> Result<Vec<SearchResultItem>> {
    let mut items = fetch_pages(plan.pages(1, 3), |page| {
        let mut url = url::Url::parse("https://linuxtracker.org/torrents/").expect("static url");
        {
            let mut qp = url.query_pairs_mut();
            qp.append_pair("q", query);
            if page > 0 {
                qp.append_pair("page", &(page + 1).to_string());
            }
        }
        let rb = client.get(url);
        async move { Ok(parse_linuxtracker_html(&fetch_text(rb, "LinuxTracker").await?)) }
    })
    .await?;
    items.truncate(plan.cap);
    Ok(items)
}

// ============================================================================
// User-Extensible Torznab (Prowlarr / Jackett) & Cardigann v11/v12 YAML
// ============================================================================

/// Standard Torznab / Newznab category IDs when the user didn't pin per-indexer categories.
fn torznab_default_cats(category: SearchCategory) -> Option<&'static str> {
    match category {
        SearchCategory::All => None,
        SearchCategory::Video => Some("2000,5000,3020"),
        SearchCategory::Audio => Some("3000"),
        SearchCategory::Software => Some("4000"),
        SearchCategory::Games => Some("1000,4050"),
        SearchCategory::Anime => Some("5070"),
        SearchCategory::Books => Some("7000,3030"),
    }
}

/// Verifies connectivity and API key auth against a user-configured Torznab endpoint (`?t=caps`).
pub async fn test_torznab_indexer(
    indexer: &TorznabIndexerConfig,
    bound_interface: Option<&str>,
    global_proxy: Option<&str>,
) -> Result<String> {
    let proxy = indexer.proxy_url.as_deref().or(global_proxy);
    let client = build_bound_http_client(bound_interface, proxy, 8)?;
    let mut url = url::Url::parse(indexer.base_url.trim())
        .with_context(|| format!("Invalid Torznab URL for '{}'", indexer.name))?;
    {
        let mut qp = url.query_pairs_mut();
        qp.append_pair("t", "caps");
        if !indexer.api_key.trim().is_empty() {
            qp.append_pair("apikey", indexer.api_key.trim());
        }
    }
    let body = fetch_text(client.get(url), &format!("Torznab '{}'", indexer.name)).await?;
    let trimmed = body.trim();
    if trimmed.contains("<error ") {
        bail!("Torznab endpoint returned an API error (check API key or URL)");
    }
    if trimmed.contains("<caps") || trimmed.contains("<rss") || trimmed.contains("<channel") {
        Ok(format!("Connected to '{}' (Torznab verified)", indexer.name))
    } else {
        bail!("Unexpected non-Torznab response from '{}'", indexer.base_url)
    }
}

/// Queries a single user-configured Prowlarr or Jackett Torznab endpoint and parses its RSS/Torznab XML.
pub async fn query_torznab_indexer(
    indexer: &TorznabIndexerConfig,
    query: &str,
    bound_interface: Option<&str>,
    global_proxy: Option<&str>,
) -> Result<Vec<SearchResultItem>> {
    query_torznab_indexer_with_plan(
        indexer,
        query,
        SearchCategory::All,
        FetchPlan { deep: false, cap: 100 },
        bound_interface,
        global_proxy,
    )
    .await
}

pub async fn query_torznab_indexer_with_plan(
    indexer: &TorznabIndexerConfig,
    query: &str,
    category: SearchCategory,
    plan: FetchPlan,
    bound_interface: Option<&str>,
    global_proxy: Option<&str>,
) -> Result<Vec<SearchResultItem>> {
    query_torznab_indexer_with_pool(
        indexer,
        query,
        category,
        plan,
        bound_interface,
        global_proxy,
        None,
    )
    .await
}

pub async fn query_torznab_indexer_with_pool(
    indexer: &TorznabIndexerConfig,
    query: &str,
    category: SearchCategory,
    plan: FetchPlan,
    bound_interface: Option<&str>,
    global_proxy: Option<&str>,
    pool: Option<&SearchHttpPool>,
) -> Result<Vec<SearchResultItem>> {
    if !indexer.enabled {
        return Ok(Vec::new());
    }

    let timeout_secs = if plan.deep { 14 } else { 10 };
    let proxy = indexer.proxy_url.as_deref().or(global_proxy);
    let client = match pool {
        Some(p) => p.client_for(bound_interface, proxy, timeout_secs)?,
        None => build_bound_http_client(bound_interface, proxy, timeout_secs)?,
    };

    let mut url = url::Url::parse(indexer.base_url.trim())
        .with_context(|| format!("Invalid Torznab URL for '{}'", indexer.name))?;
    {
        let mut qp = url.query_pairs_mut();
        qp.append_pair("t", "search");
        qp.append_pair("q", query);
        qp.append_pair("limit", &plan.cap.min(if plan.deep { 250 } else { 100 }).to_string());
        if !indexer.api_key.trim().is_empty() {
            qp.append_pair("apikey", indexer.api_key.trim());
        }
        if !indexer.categories.is_empty() {
            let cats = indexer
                .categories
                .iter()
                .map(|c| c.to_string())
                .collect::<Vec<_>>()
                .join(",");
            qp.append_pair("cat", &cats);
        } else if let Some(cats) = torznab_default_cats(category) {
            qp.append_pair("cat", cats);
        }
    }

    let label = format!("Torznab '{}'", indexer.name);
    let xml = fetch_text(client.get(url), &label).await?;
    let mut items = parse_torznab_xml(&xml, &indexer.id, &indexer.name)?;
    items.truncate(plan.cap);
    Ok(items)
}

/// Parses standard Torznab / Newznab / RSS 2.0 XML (`<item>` + `<torznab:attr name="..." value="..."/>`).
pub fn parse_torznab_xml(
    xml: &str,
    indexer_id: &str,
    indexer_name: &str,
) -> Result<Vec<SearchResultItem>> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut items = Vec::new();
    let mut in_item = false;
    let mut current_tag = String::new();

    let mut title = String::new();
    let mut link = String::new();
    let mut comments = String::new();
    let mut pub_date = None;
    let mut category = None;
    let mut size_bytes: u64 = 0;
    let mut seeders: u32 = 0;
    let mut leechers: u32 = 0;
    let mut peers: Option<u32> = None;
    let mut magnet_url: Option<String> = None;
    let mut info_hash: Option<String> = None;
    let mut enclosure_url: Option<String> = None;

    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let name = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                if name == "item" {
                    in_item = true;
                    title.clear();
                    link.clear();
                    comments.clear();
                    pub_date = None;
                    category = None;
                    size_bytes = 0;
                    seeders = 0;
                    leechers = 0;
                    peers = None;
                    magnet_url = None;
                    info_hash = None;
                    enclosure_url = None;
                } else if in_item {
                    current_tag = name.clone();
                    if name == "enclosure" || name == "attr" {
                        handle_torznab_attrs(
                            &e,
                            &name,
                            &mut enclosure_url,
                            &mut size_bytes,
                            &mut seeders,
                            &mut leechers,
                            &mut peers,
                            &mut magnet_url,
                            &mut info_hash,
                            &mut category,
                        );
                    }
                }
            }
            Ok(Event::Empty(e)) => {
                if in_item {
                    let name = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                    if name == "enclosure" || name == "attr" {
                        handle_torznab_attrs(
                            &e,
                            &name,
                            &mut enclosure_url,
                            &mut size_bytes,
                            &mut seeders,
                            &mut leechers,
                            &mut peers,
                            &mut magnet_url,
                            &mut info_hash,
                            &mut category,
                        );
                    }
                }
            }
            Ok(Event::Text(t)) => {
                if in_item {
                    let raw = String::from_utf8_lossy(&t);
                    let val = quick_xml::escape::unescape(&raw)
                        .map(|c| c.into_owned())
                        .unwrap_or_else(|_| raw.into_owned());
                    match current_tag.as_str() {
                        "title" if title.is_empty() => title = val,
                        "link" if link.is_empty() => link = val,
                        "comments" if comments.is_empty() => comments = val,
                        "pubDate" => pub_date = Some(val),
                        "size" if size_bytes == 0 => {
                            size_bytes = val.parse().unwrap_or(0);
                        }
                        "category" if category.is_none() => category = Some(val),
                        _ => {}
                    }
                }
            }
            Ok(Event::CData(c)) => {
                if in_item {
                    let val = String::from_utf8_lossy(&c).into_owned();
                    match current_tag.as_str() {
                        "title" if title.is_empty() => title = val,
                        "link" if link.is_empty() => link = val,
                        _ => {}
                    }
                }
            }
            Ok(Event::End(e)) => {
                let name = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                if name == "item" && in_item {
                    in_item = false;
                    if leechers == 0 {
                        if let Some(p) = peers {
                            leechers = p.saturating_sub(seeders);
                        }
                    }
                    if link.starts_with("magnet:") && magnet_url.is_none() {
                        magnet_url = Some(link.clone());
                    }
                    let dl = magnet_url
                        .clone()
                        .or_else(|| enclosure_url.clone())
                        .unwrap_or_else(|| link.clone());

                    if !title.is_empty() && !dl.is_empty() {
                        items.push(finalize_item(SearchResultItem {
                            indexer_id: indexer_id.to_string(),
                            indexer_name: indexer_name.to_string(),
                            title: title.clone(),
                            download_url: dl,
                            magnet_url: magnet_url.take(),
                            info_hash: info_hash.take(),
                            size_bytes,
                            seeders,
                            leechers,
                            publish_date: pub_date.take(),
                            category: category.take(),
                            details_url: if comments.is_empty() {
                                None
                            } else {
                                Some(comments.clone())
                            },
                            ..Default::default()
                        }));
                    }
                }
                current_tag.clear();
            }
            Ok(Event::Eof) => break,
            Err(e) => bail!("XML parse error on '{}': {}", indexer_name, e),
            _ => {}
        }
        buf.clear();
    }

    Ok(items)
}

#[allow(clippy::too_many_arguments)]
fn handle_torznab_attrs(
    e: &quick_xml::events::BytesStart<'_>,
    tag_name: &str,
    enclosure_url: &mut Option<String>,
    size_bytes: &mut u64,
    seeders: &mut u32,
    leechers: &mut u32,
    peers: &mut Option<u32>,
    magnet_url: &mut Option<String>,
    info_hash: &mut Option<String>,
    category: &mut Option<String>,
) {
    if tag_name == "enclosure" {
        for attr in e.attributes().flatten() {
            let k = String::from_utf8_lossy(attr.key.as_ref());
            let v = attr.unescape_value().unwrap_or_default().into_owned();
            if k == "url" && !v.is_empty() {
                *enclosure_url = Some(v);
            } else if k == "length" && *size_bytes == 0 {
                *size_bytes = v.parse().unwrap_or(0);
            }
        }
    } else if tag_name == "attr" {
        let mut attr_name = String::new();
        let mut attr_val = String::new();
        for attr in e.attributes().flatten() {
            let k = String::from_utf8_lossy(attr.key.as_ref());
            let v = attr.unescape_value().unwrap_or_default().into_owned();
            if k == "name" {
                attr_name = v;
            } else if k == "value" {
                attr_val = v;
            }
        }
        match attr_name.as_str() {
            "seeders" => *seeders = attr_val.parse().unwrap_or(0),
            "leechers" => *leechers = attr_val.parse().unwrap_or(0),
            "peers" => *peers = attr_val.parse().ok(),
            "size" if *size_bytes == 0 => *size_bytes = attr_val.parse().unwrap_or(0),
            "magneturl" if !attr_val.is_empty() => *magnet_url = Some(attr_val),
            "infohash" if !attr_val.is_empty() => *info_hash = Some(attr_val),
            "category" if category.is_none() => *category = Some(attr_val),
            _ => {}
        }
    }
}

pub fn parse_cardigann_definition_summary(yaml_source: &str) -> Result<CardigannSummary> {
    let def: CardigannYamlDefinition =
        serde_yaml::from_str(yaml_source).context("Invalid Cardigann YAML schema")?;
    if def.id.trim().is_empty() || def.name.trim().is_empty() {
        bail!("Cardigann YAML must specify non-empty 'id' and 'name'");
    }
    if def.links.is_empty() {
        bail!("Cardigann YAML missing 'links' base URL");
    }
    if def.search.paths.is_empty() {
        bail!("Cardigann YAML missing 'search.paths'");
    }
    Ok(CardigannSummary {
        id: def.id,
        name: def.name,
        description: def.description,
        links: def.links,
    })
}

fn render_cardigann_template(template: &str, query: &str, url_encode: bool) -> String {
    let val = if url_encode {
        urlencoding::encode(query).into_owned()
    } else {
        query.to_string()
    };
    template
        .replace("{{ .Keywords }}", &val)
        .replace("{{.Keywords}}", &val)
        .replace("{{ .Query.Keywords }}", &val)
        .replace("{{.Query.Keywords}}", &val)
}

/// Evaluates a user-supplied Cardigann v11/v12 YAML definition against a query.
pub async fn evaluate_cardigann_yaml(
    yaml_source: &str,
    query: &str,
    bound_interface: Option<&str>,
    proxy_url: Option<&str>,
) -> Result<Vec<SearchResultItem>> {
    evaluate_cardigann_yaml_with_pool(yaml_source, query, bound_interface, proxy_url, None).await
}

pub async fn evaluate_cardigann_yaml_with_pool(
    yaml_source: &str,
    query: &str,
    bound_interface: Option<&str>,
    proxy_url: Option<&str>,
    pool: Option<&SearchHttpPool>,
) -> Result<Vec<SearchResultItem>> {
    let def: CardigannYamlDefinition =
        serde_yaml::from_str(yaml_source).context("Invalid Cardigann YAML schema")?;
    if def.links.is_empty() {
        bail!("Cardigann YAML missing 'links' base URL");
    }

    let client = match pool {
        Some(p) => p.client_for(bound_interface, proxy_url, 10)?,
        None => build_bound_http_client(bound_interface, proxy_url, 10)?,
    };
    let mut results = Vec::new();
    let mut last_err: Option<anyhow::Error> = None;

    for p in &def.search.paths {
        let path_rendered = render_cardigann_template(&p.path, query, true);
        let is_post = p
            .method
            .as_deref()
            .is_some_and(|m| m.eq_ignore_ascii_case("post"));
        let mut merged_inputs: Vec<(String, String)> = Vec::new();
        for (k, v) in &def.search.inputs {
            merged_inputs.push((k.clone(), render_cardigann_template(v, query, false)));
        }
        for (k, v) in &p.inputs {
            let rendered = render_cardigann_template(v, query, false);
            if let Some(existing) = merged_inputs.iter_mut().find(|(ek, _)| ek == k) {
                existing.1 = rendered;
            } else {
                merged_inputs.push((k.clone(), rendered));
            }
        }

        let mut fetched: Option<(String, String)> = None;
        for raw_base in &def.links {
            let base = raw_base.trim().trim_end_matches('/');
            if base.is_empty() {
                continue;
            }
            let Ok(mut url) =
                url::Url::parse(&format!("{}/{}", base, path_rendered.trim_start_matches('/')))
            else {
                continue;
            };
            let mut rb = if is_post {
                let mut ser = url::form_urlencoded::Serializer::new(String::new());
                for (k, v) in &merged_inputs {
                    ser.append_pair(k, v);
                }
                client
                    .post(url)
                    .header(
                        reqwest::header::CONTENT_TYPE,
                        "application/x-www-form-urlencoded",
                    )
                    .body(ser.finish())
            } else {
                if !merged_inputs.is_empty() {
                    let mut qp = url.query_pairs_mut();
                    for (k, v) in &merged_inputs {
                        qp.append_pair(k, v);
                    }
                }
                client.get(url)
            };
            for (hk, hv) in &def.search.headers {
                match hv {
                    serde_yaml::Value::String(s) => {
                        rb = rb.header(hk, s);
                    }
                    serde_yaml::Value::Sequence(seq) => {
                        for item in seq {
                            if let Some(s) = item.as_str() {
                                rb = rb.header(hk, s);
                            }
                        }
                    }
                    _ => {}
                }
            }
            match fetch_text(rb, &def.name).await {
                Ok(body) => {
                    fetched = Some((base.to_string(), body));
                    break;
                }
                Err(e) => last_err = Some(e),
            }
        }

        let Some((base, body)) = fetched else {
            continue;
        };
        if let Some(ref msg) = def
            .search
            .response
            .as_ref()
            .and_then(|r| r.no_results_message.as_ref())
        {
            if !msg.is_empty() && body.contains(msg.as_str()) {
                continue;
            }
        }
        let resp_kind = p
            .response
            .as_ref()
            .map(|r| r.kind.to_ascii_lowercase())
            .or_else(|| {
                def.search
                    .response
                    .as_ref()
                    .and_then(|r| r.kind.as_deref().map(str::to_ascii_lowercase))
            })
            .unwrap_or_else(|| "html".to_string());

        if resp_kind == "json" {
            results.extend(extract_cardigann_json(&def, &body)?);
        } else if resp_kind == "xml" {
            results.extend(parse_torznab_xml(&body, &def.id, &def.name)?);
        } else {
            results.extend(extract_cardigann_html(&def, &base, &body));
        }
    }

    if results.is_empty() {
        if let Some(e) = last_err {
            return Err(e);
        }
    }
    Ok(results)
}

fn extract_cardigann_json(
    def: &CardigannYamlDefinition,
    body: &str,
) -> Result<Vec<SearchResultItem>> {
    let root: serde_json::Value = serde_json::from_str(body)?;
    let row_sel = def
        .search
        .effective_rows()
        .map(|r| r.selector.as_str())
        .unwrap_or("");
    let rows_val = json_dot_lookup(&root, row_sel).unwrap_or(&root);
    let Some(arr) = rows_val.as_array() else {
        return Ok(Vec::new());
    };
    let fields = def.search.effective_fields();

    let mut out = Vec::new();
    for row in arr {
        let get_str = |field: &str| -> Option<String> {
            let f = fields.get(field)?;
            let raw = if let Some(ref sel) = f.selector {
                let v = json_dot_lookup(row, sel)?;
                match v {
                    serde_json::Value::String(s) => s.clone(),
                    serde_json::Value::Number(n) => n.to_string(),
                    serde_json::Value::Bool(b) => b.to_string(),
                    _ => return None,
                }
            } else {
                f.text.clone()?
            };
            let cleaned = apply_cardigann_filters(raw, &f.filters).trim().to_string();
            (!cleaned.is_empty()).then_some(cleaned)
        };

        let title = get_str("title").unwrap_or_default();
        let info_hash = get_str("infohash");
        let magnet = get_str("magnet").or_else(|| {
            info_hash.as_ref().map(|ih| {
                format!(
                    "magnet:?xt=urn:btih:{}&dn={}",
                    ih,
                    urlencoding::encode(&title)
                )
            })
        });
        let dl = magnet
            .clone()
            .or_else(|| get_str("download"))
            .unwrap_or_default();
        if title.is_empty() || dl.is_empty() {
            continue;
        }
        let size_bytes = get_str("size")
            .map(|s| {
                s.trim()
                    .parse::<u64>()
                    .unwrap_or_else(|_| parse_human_size_bytes(&s))
            })
            .unwrap_or(0);
        let seeders = get_str("seeders")
            .and_then(|s| s.replace(',', "").trim().parse::<u32>().ok())
            .unwrap_or(0);
        let leechers = get_str("leechers")
            .and_then(|s| s.replace(',', "").trim().parse::<u32>().ok())
            .unwrap_or(0);

        out.push(finalize_item(SearchResultItem {
            indexer_id: def.id.clone(),
            indexer_name: def.name.clone(),
            title,
            download_url: dl,
            magnet_url: magnet,
            info_hash,
            size_bytes,
            seeders,
            leechers,
            publish_date: get_str("date"),
            category: get_str("category"),
            details_url: get_str("details"),
            ..Default::default()
        }));
    }
    Ok(out)
}

fn json_dot_lookup<'a>(val: &'a serde_json::Value, path: &str) -> Option<&'a serde_json::Value> {
    let trimmed = path.trim().trim_start_matches('.');
    if trimmed.is_empty() || trimmed == "$" {
        return Some(val);
    }
    let mut cur = val;
    for part in trimmed.split('.') {
        cur = cur.get(part)?;
    }
    Some(cur)
}

fn resolve_relative_url(base_url: &str, raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with("magnet:")
    {
        trimmed.to_string()
    } else {
        format!("{}/{}", base_url.trim_end_matches('/'), trimmed.trim_start_matches('/'))
    }
}

fn apply_cardigann_filters(mut val: String, filters: &[CardigannFilter]) -> String {
    for f in filters {
        match f.name.to_ascii_lowercase().as_str() {
            "trim" => val = val.trim().to_string(),
            "tolower" => val = val.to_lowercase(),
            "toupper" => val = val.to_uppercase(),
            "urldecode" => {
                if let Ok(decoded) = urlencoding::decode(&val) {
                    val = decoded.into_owned();
                }
            }
            "urlencode" => {
                val = urlencoding::encode(&val).into_owned();
            }
            "prepend" => {
                if let Some(s) = f.args.as_ref().and_then(|a| a.as_str()) {
                    val = format!("{s}{val}");
                }
            }
            "append" => {
                if let Some(s) = f.args.as_ref().and_then(|a| a.as_str()) {
                    val.push_str(s);
                }
            }
            "regexp" => {
                if let Some(pat) = f.args.as_ref().and_then(|a| a.as_str()) {
                    if let Ok(re) = Regex::new(pat) {
                        val = re
                            .captures(&val)
                            .and_then(|c| c.get(1).or_else(|| c.get(0)))
                            .map(|m| m.as_str().to_string())
                            .unwrap_or_default();
                    }
                }
            }
            "split" => {
                if let Some(seq) = f.args.as_ref().and_then(|a| a.as_sequence()) {
                    if seq.len() >= 2 {
                        if let Some(sep) = seq[0].as_str() {
                            let idx_opt = seq[1]
                                .as_i64()
                                .or_else(|| seq[1].as_str().and_then(|s| s.parse::<i64>().ok()));
                            if let Some(raw_idx) = idx_opt {
                                let parts: Vec<&str> = val.split(sep).collect();
                                let resolved = if raw_idx < 0 {
                                    parts.len().checked_sub((-raw_idx) as usize)
                                } else {
                                    Some(raw_idx as usize)
                                };
                                val = resolved
                                    .and_then(|i| parts.get(i))
                                    .map(|s| (*s).to_string())
                                    .unwrap_or_default();
                            }
                        }
                    }
                }
            }
            "querystring" => {
                if let Some(param) = f.args.as_ref().and_then(|a| a.as_str()) {
                    let query_part = val.split_once('?').map(|(_, q)| q).unwrap_or(&val);
                    val = url::form_urlencoded::parse(query_part.as_bytes())
                        .find(|(k, _)| k == param)
                        .map(|(_, v)| v.into_owned())
                        .unwrap_or_default();
                }
            }
            "replace" => {
                if let Some(seq) = f.args.as_ref().and_then(|a| a.as_sequence()) {
                    if seq.len() >= 2 {
                        if let (Some(from), Some(to)) = (seq[0].as_str(), seq[1].as_str()) {
                            val = val.replace(from, to);
                        }
                    }
                }
            }
            "re_replace" => {
                if let Some(seq) = f.args.as_ref().and_then(|a| a.as_sequence()) {
                    if seq.len() >= 2 {
                        if let (Some(pat), Some(repl)) = (seq[0].as_str(), seq[1].as_str()) {
                            if let Ok(re) = Regex::new(pat) {
                                val = re.replace_all(&val, repl).into_owned();
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    val
}

fn extract_cardigann_dom_field(
    row: &scraper::ElementRef<'_>,
    field: &CardigannFieldSelector,
) -> Option<String> {
    if field.selector.is_none() && field.attribute.is_none() {
        return field
            .text
            .clone()
            .map(|t| apply_cardigann_filters(t, &field.filters));
    }

    let target_el = match field.selector.as_deref().map(str::trim) {
        None | Some("") | Some("self") => Some(*row),
        Some(sel_str) => {
            let sel = scraper::Selector::parse(sel_str).ok()?;
            row.select(&sel).next()
        }
    };
    let el = target_el?;

    let raw = if let Some(ref attr) = field.attribute {
        el.value().attr(attr).map(str::to_string)
    } else {
        let removed_ids: HashSet<_> = field
            .remove
            .as_deref()
            .and_then(|r| scraper::Selector::parse(r.trim()).ok())
            .map(|rem_sel| el.select(&rem_sel).map(|e| e.id()).collect())
            .unwrap_or_default();

        let joined = if removed_ids.is_empty() {
            el.text()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        } else {
            el.descendants()
                .filter_map(|node| {
                    let text = node.value().as_text()?;
                    if node.ancestors().any(|anc| removed_ids.contains(&anc.id())) {
                        return None;
                    }
                    let t = text.trim();
                    (!t.is_empty()).then_some(t)
                })
                .collect::<Vec<_>>()
                .join(" ")
        };
        (!joined.is_empty()).then_some(joined)
    }?;

    let filtered = apply_cardigann_filters(raw, &field.filters);
    let cleaned = filtered.trim().to_string();
    (!cleaned.is_empty()).then_some(cleaned)
}

pub fn extract_cardigann_html(
    def: &CardigannYamlDefinition,
    base_url: &str,
    html: &str,
) -> Vec<SearchResultItem> {
    let fields = def.search.effective_fields();
    if let (false, Some(row_cfg)) = (fields.is_empty(), def.search.effective_rows()) {
        if let Ok(row_sel) = scraper::Selector::parse(row_cfg.selector.trim()) {
            let doc = scraper::Html::parse_document(html);
            let mut out = Vec::new();
            let skip = row_cfg.after.unwrap_or(0);
            for row in doc.select(&row_sel).skip(skip) {
                let get_field = |name: &str| -> Option<String> {
                    fields
                        .get(name)
                        .and_then(|f| extract_cardigann_dom_field(&row, f))
                };

                let title = get_field("title").unwrap_or_default();
                let raw_ih = get_field("infohash");
                let raw_magnet = get_field("magnet");
                let raw_dl = get_field("download").map(|u| resolve_relative_url(base_url, &u));
                let norm_ih = normalize_btih(
                    raw_ih.as_deref(),
                    raw_magnet.as_deref().or(raw_dl.as_deref()),
                );
                let magnet = norm_ih
                    .as_ref()
                    .map(|ih| build_boosted_magnet(ih, &title, raw_magnet.as_deref()))
                    .or(raw_magnet);
                let dl = magnet
                    .clone()
                    .or(raw_dl)
                    .unwrap_or_default();
                if title.is_empty() || dl.is_empty() {
                    continue;
                }

                let size_bytes = get_field("size")
                    .map(|s| {
                        s.trim()
                            .parse::<u64>()
                            .unwrap_or_else(|_| parse_human_size_bytes(&s))
                    })
                    .unwrap_or(0);
                let seeders_opt = get_field("seeders")
                    .and_then(|s| s.replace(',', "").trim().parse::<u32>().ok());
                let leechers = get_field("leechers")
                    .and_then(|s| s.replace(',', "").trim().parse::<u32>().ok())
                    .unwrap_or(0);
                let details_url = get_field("details").map(|u| resolve_relative_url(base_url, &u));

                out.push(finalize_item(SearchResultItem {
                    indexer_id: def.id.clone(),
                    indexer_name: def.name.clone(),
                    title,
                    download_url: dl,
                    magnet_url: magnet,
                    info_hash: norm_ih,
                    size_bytes,
                    seeders: seeders_opt.unwrap_or(0),
                    leechers,
                    publish_date: get_field("date"),
                    category: get_field("category"),
                    details_url,
                    swarm_stats_unknown: seeders_opt.is_none(),
                    ..Default::default()
                }));
            }
            if !out.is_empty() {
                return out;
            }
        }
    }

    // Legacy fallback when minimal YAML omits structured `fields` or uses non-CSS row selectors
    let tr_re = Regex::new(r"(?is)<tr[^>]*>(.*?)</tr>").unwrap();
    let magnet_re = Regex::new(r#"(?i)href=["'](magnet:\?xt=urn:btih:[^"']+)["']"#).unwrap();
    let torrent_re = Regex::new(r#"(?i)href=["']([^"']+\.torrent[^"']*)["']"#).unwrap();
    let tag_strip_re = Regex::new(r"(?is)<[^>]+>").unwrap();

    let mut out = Vec::new();
    for cap in tr_re.captures_iter(html) {
        let row_html = &cap[1];
        let magnet = magnet_re.captures(row_html).map(|c| c[1].to_string());
        let torrent_href = torrent_re
            .captures(row_html)
            .map(|c| resolve_relative_url(base_url, &c[1]));

        let Some(dl) = magnet.clone().or(torrent_href) else {
            continue;
        };

        let plain = tag_strip_re
            .replace_all(row_html, " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if plain.is_empty() {
            continue;
        }
        out.push(finalize_item(SearchResultItem {
            indexer_id: def.id.clone(),
            indexer_name: def.name.clone(),
            title: plain.chars().take(160).collect(),
            download_url: dl,
            magnet_url: magnet,
            swarm_stats_unknown: true,
            ..Default::default()
        }));
    }
    out
}

// ============================================================================
// Cross-Engine BTIH Deduplicator, Corroboration Merger & Multi-Sort Engine
// ============================================================================

/// Maps an item's upstream origin to a canonical tracker family so meta-index mirrors
/// (e.g. `Knaben • TPB` + `ApiBay`) do not falsely trigger multi-engine verification.
fn canonical_origin_family(item: &SearchResultItem) -> String {
    if item.indexer_id == "knaben" {
        let lower = item.indexer_name.to_ascii_lowercase();
        if lower.contains("tpb") || lower.contains("pirate") {
            return "tpb".to_string();
        }
        if let Some((_, sub)) = item.indexer_name.split_once('•') {
            let s = sub.trim().to_ascii_lowercase();
            if !s.is_empty() {
                return s;
            }
        }
    }
    if item.indexer_id == "apibay" {
        return "tpb".to_string();
    }
    item.indexer_id.clone()
}

fn merge_search_item(dst: &mut SearchResultItem, item: SearchResultItem, origin_set: &mut HashSet<String>) {
    origin_set.insert(canonical_origin_family(&item));
    for src in item.sources {
        if !dst.sources.contains(&src) {
            dst.sources.push(src);
        }
    }
    if item.seeders > dst.seeders {
        dst.seeders = item.seeders;
    }
    if item.leechers > dst.leechers {
        dst.leechers = item.leechers;
    }
    dst.swarm_stats_unknown = dst.swarm_stats_unknown && item.swarm_stats_unknown;
    if dst.size_bytes == 0 && item.size_bytes > 0 {
        dst.size_bytes = item.size_bytes;
    }
    if (dst.title.len() < 32 || dst.title.ends_with("...")) && item.title.len() > dst.title.len() {
        dst.title = item.title;
        dst.quality_tags = extract_quality_tags(&dst.title);
    }
    if item.relevance > dst.relevance {
        dst.relevance = item.relevance;
    }
    if dst.category.is_none() {
        dst.category = item.category;
    }
    if dst.details_url.is_none() {
        dst.details_url = item.details_url;
    }
    if dst.created_unix.is_none() {
        dst.created_unix = item.created_unix;
    }
    if dst.publish_date.is_none() {
        dst.publish_date = item.publish_date;
    }
    if dst.uploader.is_none() {
        dst.uploader = item.uploader;
    }
    dst.verified = dst.verified || item.verified || origin_set.len() >= 2;
    dst.suspicious = dst.suspicious || item.suspicious;
    dst.health_score = compute_health_score_ext(
        dst.seeders,
        dst.leechers,
        dst.sources.len(),
        dst.verified,
        dst.suspicious,
        dst.swarm_stats_unknown,
    );
}

pub fn deduplicate_and_rank_results(
    raw_items: Vec<SearchResultItem>,
    sort_by: &str,
    min_seeders: u32,
) -> Vec<SearchResultItem> {
    let mut by_hash: HashMap<String, usize> = HashMap::new();
    let mut by_title_size: HashMap<(String, u64), usize> = HashMap::new();
    let mut merged: Vec<SearchResultItem> = Vec::with_capacity(raw_items.len());
    let mut origin_sets_by_idx: Vec<HashSet<String>> = Vec::with_capacity(raw_items.len());

    for item in raw_items {
        let item = finalize_item(item);
        if let Some(ref ih) = item.info_hash {
            if let Some(&existing_idx) = by_hash.get(ih) {
                merge_search_item(
                    &mut merged[existing_idx],
                    item,
                    &mut origin_sets_by_idx[existing_idx],
                );
                continue;
            }
            let idx = merged.len();
            by_hash.insert(ih.clone(), idx);
            let mut origins = HashSet::new();
            origins.insert(canonical_origin_family(&item));
            origin_sets_by_idx.push(origins);
            merged.push(item);
        } else {
            let folded = fold_search_text(&item.title);
            let mb_bucket = item.size_bytes / 1_048_576;
            let key = (folded, mb_bucket);
            if item.size_bytes > 0 && !key.0.is_empty() {
                if let Some(&existing_idx) = by_title_size.get(&key) {
                    merge_search_item(
                        &mut merged[existing_idx],
                        item,
                        &mut origin_sets_by_idx[existing_idx],
                    );
                    continue;
                }
                let idx = merged.len();
                by_title_size.insert(key, idx);
            }
            let mut origins = HashSet::new();
            origins.insert(canonical_origin_family(&item));
            origin_sets_by_idx.push(origins);
            merged.push(item);
        }
    }

    if min_seeders > 0 {
        merged.retain(|i| i.seeders >= min_seeders);
    }

    sort_search_items(&mut merged, sort_by);
    merged
}

/// Fast path for cache hits: filters already-deduplicated items without re-running `finalize_item`.
pub fn filter_and_sort_cached_items(
    items: &[SearchResultItem],
    sort_by: &str,
    min_seeders: u32,
) -> Vec<SearchResultItem> {
    let mut out: Vec<SearchResultItem> = if min_seeders > 0 {
        items
            .iter()
            .filter(|i| i.seeders >= min_seeders)
            .cloned()
            .collect()
    } else {
        items.to_vec()
    };
    sort_search_items(&mut out, sort_by);
    out
}

pub fn sort_search_items(items: &mut [SearchResultItem], sort_by: &str) {
    match sort_by {
        "relevance" => items.sort_by(|a, b| {
            a.suspicious
                .cmp(&b.suspicious)
                .then_with(|| {
                    best_match_score(b)
                        .partial_cmp(&best_match_score(a))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .then_with(|| b.relevance.cmp(&a.relevance))
                .then_with(|| b.seeders.cmp(&a.seeders))
        }),
        "health" => items.sort_by(|a, b| {
            a.suspicious
                .cmp(&b.suspicious)
                .then_with(|| b.health_score.cmp(&a.health_score))
                .then_with(|| b.seeders.cmp(&a.seeders))
        }),
        "size_desc" => items.sort_by(|a, b| {
            b.size_bytes
                .cmp(&a.size_bytes)
                .then_with(|| b.seeders.cmp(&a.seeders))
        }),
        "size_asc" => items.sort_by(|a, b| {
            a.size_bytes
                .cmp(&b.size_bytes)
                .then_with(|| b.seeders.cmp(&a.seeders))
        }),
        "newest" => items.sort_by(|a, b| {
            b.created_unix
                .unwrap_or(0)
                .cmp(&a.created_unix.unwrap_or(0))
                .then_with(|| b.seeders.cmp(&a.seeders))
        }),
        _ => items.sort_by(|a, b| {
            a.suspicious
                .cmp(&b.suspicious)
                .then_with(|| b.seeders.cmp(&a.seeders))
                .then_with(|| b.health_score.cmp(&a.health_score))
                .then_with(|| b.relevance.cmp(&a.relevance))
        }),
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_fanout_tasks(
    set: &mut tokio::task::JoinSet<(ProviderSearchStat, Vec<SearchResultItem>)>,
    pool: &std::sync::Arc<SearchHttpPool>,
    builtin_providers: &[BuiltinProviderConfig],
    torznab_indexers: &[TorznabIndexerConfig],
    cardigann_yamls: &[String],
    query: &str,
    category: SearchCategory,
    plan: FetchPlan,
    bound_interface: Option<&str>,
    global_proxy: Option<&str>,
) {
    let builtin_timeout = Duration::from_secs(if plan.deep { 12 } else { 8 });
    let catalog_timeout = Duration::from_secs(14);
    let custom_timeout = Duration::from_secs(if plan.deep { 14 } else { 8 });

    let shared_client = pool
        .client_for(
            bound_interface,
            global_proxy,
            if plan.deep { 11 } else { 7 },
        )
        .ok();
    let catalog_client = pool
        .client_for(bound_interface, global_proxy, 13)
        .ok();

    for provider in builtin_providers
        .iter()
        .filter(|p| p.enabled && provider_supports_category(&p.id, category))
        .cloned()
    {
        let q = query.to_string();
        let is_catalog = matches!(
            provider.id.as_str(),
            "academic_torrents" | "fosstorrents"
        );
        let client_opt = if is_catalog {
            catalog_client.clone()
        } else {
            shared_client.clone()
        };
        let eff_timeout = if is_catalog {
            catalog_timeout
        } else {
            builtin_timeout
        };
        let pool_ref = pool.clone();
        set.spawn(async move {
            let t0 = Instant::now();
            if let Err(cooldown_msg) = pool_ref.allow_provider(&provider.id) {
                return (
                    ProviderSearchStat {
                        provider_id: provider.id,
                        provider_name: provider.name,
                        ok: false,
                        result_count: 0,
                        elapsed_ms: 0,
                        error: Some(cooldown_msg),
                    },
                    Vec::new(),
                );
            }
            let Some(client) = client_opt else {
                return (
                    ProviderSearchStat {
                        provider_id: provider.id,
                        provider_name: provider.name,
                        ok: false,
                        result_count: 0,
                        elapsed_ms: t0.elapsed().as_millis() as u64,
                        error: Some("Failed to initialize bound HTTP client".to_string()),
                    },
                    Vec::new(),
                );
            };

            let fut = async {
                match provider.id.as_str() {
                    "knaben" => query_knaben(&client, &q, category, plan).await,
                    "bitsearch" => query_bitsearch(&client, &q, category, plan).await,
                    "torrents_csv" => query_torrents_csv(&client, &q, plan).await,
                    "apibay" => query_apibay(&client, &q, category, plan).await,
                    "nyaa" => query_nyaa(&client, &q, category, plan).await,
                    "archive_org" => query_archive_org(&client, &q, category, plan).await,
                    "academic_torrents" => {
                        query_academic_torrents_with_pool(&pool_ref, &client, &q, category, plan)
                            .await
                    }
                    "fosstorrents" => {
                        query_fosstorrents_with_pool(&pool_ref, &client, &q, category, plan).await
                    }
                    "linuxtracker" => query_linuxtracker(&client, &q, plan).await,
                    "subsplease" => query_subsplease(&client, &q, plan).await,
                    "tokyotosho" => query_tokyotosho(&client, &q, plan).await,
                    "dmhy" => query_dmhy(&client, &q, plan).await,
                    "acg_rip" => query_acg_rip(&client, &q, plan).await,
                    "mikan" => query_mikan(&client, &q, plan).await,
                    "fitgirl" => query_fitgirl(&client, &q, plan).await,
                    other => bail!("Unknown built-in provider '{}'", other),
                }
            };

            match tokio::time::timeout(eff_timeout, fut).await {
                Ok(Ok(items)) => {
                    pool_ref.record_outcome(&provider.id, true, None);
                    (
                        ProviderSearchStat {
                            provider_id: provider.id,
                            provider_name: provider.name,
                            ok: true,
                            result_count: items.len(),
                            elapsed_ms: t0.elapsed().as_millis() as u64,
                            error: None,
                        },
                        items,
                    )
                }
                Ok(Err(e)) => {
                    let msg = e.to_string();
                    pool_ref.record_outcome(&provider.id, false, Some(&msg));
                    (
                        ProviderSearchStat {
                            provider_id: provider.id,
                            provider_name: provider.name,
                            ok: false,
                            result_count: 0,
                            elapsed_ms: t0.elapsed().as_millis() as u64,
                            error: Some(msg),
                        },
                        Vec::new(),
                    )
                }
                Err(_) => {
                    let msg = format!("Timed out ({}s)", eff_timeout.as_secs());
                    pool_ref.record_outcome(&provider.id, false, Some(&msg));
                    (
                        ProviderSearchStat {
                            provider_id: provider.id,
                            provider_name: provider.name,
                            ok: false,
                            result_count: 0,
                            elapsed_ms: t0.elapsed().as_millis() as u64,
                            error: Some(msg),
                        },
                        Vec::new(),
                    )
                }
            }
        });
    }

    for idx in torznab_indexers.iter().filter(|i| i.enabled).cloned() {
        let q = query.to_string();
        let bi = bound_interface.map(str::to_string);
        let gp = global_proxy.map(str::to_string);
        let pool_ref = pool.clone();
        set.spawn(async move {
            let t0 = Instant::now();
            if let Err(cooldown_msg) = pool_ref.allow_provider(&idx.id) {
                return (
                    ProviderSearchStat {
                        provider_id: idx.id,
                        provider_name: idx.name,
                        ok: false,
                        result_count: 0,
                        elapsed_ms: 0,
                        error: Some(cooldown_msg),
                    },
                    Vec::new(),
                );
            }
            match tokio::time::timeout(
                custom_timeout,
                query_torznab_indexer_with_pool(
                    &idx,
                    &q,
                    category,
                    plan,
                    bi.as_deref(),
                    gp.as_deref(),
                    Some(pool_ref.as_ref()),
                ),
            )
            .await
            {
                Ok(Ok(items)) => {
                    pool_ref.record_outcome(&idx.id, true, None);
                    (
                        ProviderSearchStat {
                            provider_id: idx.id,
                            provider_name: idx.name,
                            ok: true,
                            result_count: items.len(),
                            elapsed_ms: t0.elapsed().as_millis() as u64,
                            error: None,
                        },
                        items,
                    )
                }
                Ok(Err(e)) => {
                    let msg = e.to_string();
                    pool_ref.record_outcome(&idx.id, false, Some(&msg));
                    (
                        ProviderSearchStat {
                            provider_id: idx.id,
                            provider_name: idx.name,
                            ok: false,
                            result_count: 0,
                            elapsed_ms: t0.elapsed().as_millis() as u64,
                            error: Some(msg),
                        },
                        Vec::new(),
                    )
                }
                Err(_) => {
                    let msg = format!("Timed out ({}s)", custom_timeout.as_secs());
                    pool_ref.record_outcome(&idx.id, false, Some(&msg));
                    (
                        ProviderSearchStat {
                            provider_id: idx.id,
                            provider_name: idx.name,
                            ok: false,
                            result_count: 0,
                            elapsed_ms: t0.elapsed().as_millis() as u64,
                            error: Some(msg),
                        },
                        Vec::new(),
                    )
                }
            }
        });
    }

    for (i, yaml) in cardigann_yamls.iter().cloned().enumerate() {
        let q = query.to_string();
        let bi = bound_interface.map(str::to_string);
        let gp = global_proxy.map(str::to_string);
        let pool_ref = pool.clone();
        set.spawn(async move {
            let t0 = Instant::now();
            let pid = format!("cardigann_{}", i + 1);
            let pname = format!("Cardigann #{}", i + 1);
            if let Err(cooldown_msg) = pool_ref.allow_provider(&pid) {
                return (
                    ProviderSearchStat {
                        provider_id: pid,
                        provider_name: pname,
                        ok: false,
                        result_count: 0,
                        elapsed_ms: 0,
                        error: Some(cooldown_msg),
                    },
                    Vec::new(),
                );
            }
            match tokio::time::timeout(
                custom_timeout,
                evaluate_cardigann_yaml_with_pool(
                    &yaml,
                    &q,
                    bi.as_deref(),
                    gp.as_deref(),
                    Some(pool_ref.as_ref()),
                ),
            )
            .await
            {
                Ok(Ok(items)) => {
                    pool_ref.record_outcome(&pid, true, None);
                    (
                        ProviderSearchStat {
                            provider_id: pid,
                            provider_name: items
                                .first()
                                .map(|x| x.indexer_name.clone())
                                .unwrap_or(pname),
                            ok: true,
                            result_count: items.len(),
                            elapsed_ms: t0.elapsed().as_millis() as u64,
                            error: None,
                        },
                        items,
                    )
                }
                Ok(Err(e)) => {
                    let msg = e.to_string();
                    pool_ref.record_outcome(&pid, false, Some(&msg));
                    (
                        ProviderSearchStat {
                            provider_id: pid,
                            provider_name: pname,
                            ok: false,
                            result_count: 0,
                            elapsed_ms: t0.elapsed().as_millis() as u64,
                            error: Some(msg),
                        },
                        Vec::new(),
                    )
                }
                Err(_) => {
                    let msg = format!("Timed out ({}s)", custom_timeout.as_secs());
                    pool_ref.record_outcome(&pid, false, Some(&msg));
                    (
                        ProviderSearchStat {
                            provider_id: pid,
                            provider_name: pname,
                            ok: false,
                            result_count: 0,
                            elapsed_ms: t0.elapsed().as_millis() as u64,
                            error: Some(msg),
                        },
                        Vec::new(),
                    )
                }
            }
        });
    }
}

async fn run_fanout_pass(
    pool: &std::sync::Arc<SearchHttpPool>,
    builtin_providers: &[BuiltinProviderConfig],
    torznab_indexers: &[TorznabIndexerConfig],
    cardigann_yamls: &[String],
    query: &str,
    category: SearchCategory,
    plan: FetchPlan,
    bound_interface: Option<String>,
    global_proxy: Option<String>,
) -> (Vec<ProviderSearchStat>, Vec<SearchResultItem>) {
    let mut set = tokio::task::JoinSet::new();
    spawn_fanout_tasks(
        &mut set,
        pool,
        builtin_providers,
        torznab_indexers,
        cardigann_yamls,
        query,
        category,
        plan,
        bound_interface.as_deref(),
        global_proxy.as_deref(),
    );
    let mut raw_items = Vec::new();
    let mut provider_stats = Vec::new();
    while let Some(res) = set.join_next().await {
        if let Ok((stat, items)) = res {
            provider_stats.push(stat);
            raw_items.extend(items);
        }
    }
    (provider_stats, raw_items)
}

// ============================================================================
// BEP-15 UDP Tracker Swarm Scrape (Zero-Leak Interface Bound, <=74 hashes/pkt)
// ============================================================================

const BEP15_PROTOCOL_ID: u64 = 0x417_2710_1980;
const BEP15_MAX_SCRAPE_HASHES: usize = 74;
const SCRAPE_UDP_TRACKERS: &[&str] = &[
    "tracker.opentrackr.org:1337",
    "open.stealth.si:80",
];

pub fn encode_bep15_connect(tx_id: u32) -> [u8; 16] {
    let mut buf = [0u8; 16];
    buf[0..8].copy_from_slice(&BEP15_PROTOCOL_ID.to_be_bytes());
    buf[8..12].copy_from_slice(&0u32.to_be_bytes());
    buf[12..16].copy_from_slice(&tx_id.to_be_bytes());
    buf
}

pub fn parse_bep15_connect(buf: &[u8], expected_tx: u32) -> Result<u64> {
    if buf.len() < 16 {
        bail!("BEP-15 connect response truncated ({} bytes)", buf.len());
    }
    let action = u32::from_be_bytes(buf[0..4].try_into().unwrap());
    let tx_id = u32::from_be_bytes(buf[4..8].try_into().unwrap());
    if action != 0 || tx_id != expected_tx {
        bail!("BEP-15 connect mismatch (action={action}, tx={tx_id})");
    }
    Ok(u64::from_be_bytes(buf[8..16].try_into().unwrap()))
}

pub fn encode_bep15_scrape(conn_id: u64, tx_id: u32, hashes: &[[u8; 20]]) -> Vec<u8> {
    let take = hashes.len().min(BEP15_MAX_SCRAPE_HASHES);
    let mut buf = Vec::with_capacity(16 + take * 20);
    buf.extend_from_slice(&conn_id.to_be_bytes());
    buf.extend_from_slice(&2u32.to_be_bytes());
    buf.extend_from_slice(&tx_id.to_be_bytes());
    for h in hashes.iter().take(take) {
        buf.extend_from_slice(h);
    }
    buf
}

pub fn parse_bep15_scrape(
    buf: &[u8],
    expected_tx: u32,
    hashes: &[[u8; 20]],
) -> Result<HashMap<[u8; 20], (u32, u32)>> {
    if buf.len() < 8 {
        bail!("BEP-15 scrape response truncated ({} bytes)", buf.len());
    }
    let action = u32::from_be_bytes(buf[0..4].try_into().unwrap());
    let tx_id = u32::from_be_bytes(buf[4..8].try_into().unwrap());
    if action != 2 || tx_id != expected_tx {
        bail!("BEP-15 scrape mismatch (action={action}, tx={tx_id})");
    }
    let records = &buf[8..];
    let count = (records.len() / 12).min(hashes.len());
    let mut out = HashMap::with_capacity(count);
    for (idx, chunk) in records.chunks_exact(12).take(count).enumerate() {
        let seeders = u32::from_be_bytes(chunk[0..4].try_into().unwrap());
        let leechers = u32::from_be_bytes(chunk[8..12].try_into().unwrap());
        out.insert(hashes[idx], (seeders, leechers));
    }
    Ok(out)
}

async fn scrape_single_udp_tracker(
    host_port: &str,
    hashes: &[[u8; 20]],
    bound_interface: Option<&str>,
) -> Result<HashMap<[u8; 20], (u32, u32)>> {
    let addr = tokio::net::lookup_host(host_port)
        .await?
        .next()
        .ok_or_else(|| anyhow!("No DNS address for UDP tracker {host_port}"))?;
    let sock = slipstream_net::create_bound_udp_socket(addr.is_ipv6(), bound_interface)?;
    sock.connect(addr).await?;

    let tx_connect = rand::rng().next_u32();
    let req_connect = encode_bep15_connect(tx_connect);
    sock.send(&req_connect).await?;
    let mut resp = [0u8; 2048];
    let n = sock.recv(&mut resp).await?;
    let conn_id = parse_bep15_connect(&resp[..n], tx_connect)?;

    let tx_scrape = rand::rng().next_u32();
    let req_scrape = encode_bep15_scrape(conn_id, tx_scrape, hashes);
    sock.send(&req_scrape).await?;
    let n2 = sock.recv(&mut resp).await?;
    parse_bep15_scrape(&resp[..n2], tx_scrape, hashes)
}

/// Enriches unknown/zero-seeder items in place via bounded BEP-15 UDP tracker scrape.
/// Disabled automatically when `has_proxy` is true so raw UDP never bypasses a SOCKS5 proxy.
pub async fn enrich_swarm_counts_bep15(
    items: &mut [SearchResultItem],
    bound_interface: Option<&str>,
    has_proxy: bool,
) -> Vec<(String, u32, u32, u8)> {
    if has_proxy || items.is_empty() {
        return Vec::new();
    }

    let mut candidates: Vec<(u8, String, [u8; 20])> = Vec::new();
    let mut seen_hashes: HashSet<String> = HashSet::new();
    for it in items.iter() {
        if !(it.swarm_stats_unknown || it.seeders == 0) {
            continue;
        }
        let Some(ref ih_hex) = it.info_hash else {
            continue;
        };
        if !seen_hashes.insert(ih_hex.clone()) {
            continue;
        }
        let Ok(raw) = hex::decode(ih_hex) else {
            continue;
        };
        if let Ok(arr) = <[u8; 20]>::try_from(raw.as_slice()) {
            candidates.push((it.relevance, ih_hex.clone(), arr));
        }
    }
    if candidates.is_empty() {
        return Vec::new();
    }

    candidates.sort_by(|a, b| b.0.cmp(&a.0));
    candidates.truncate(BEP15_MAX_SCRAPE_HASHES);
    let bin_hashes: Vec<[u8; 20]> = candidates.iter().map(|c| c.2).collect();

    let scrape_fut = futures::future::join_all(
        SCRAPE_UDP_TRACKERS
            .iter()
            .map(|t| scrape_single_udp_tracker(t, &bin_hashes, bound_interface)),
    );

    let Ok(tracker_results) = tokio::time::timeout(Duration::from_millis(1100), scrape_fut).await
    else {
        return Vec::new();
    };

    let mut merged: HashMap<String, (u32, u32)> = HashMap::new();
    for res in tracker_results.into_iter().flatten() {
        for (hash_bytes, (s, l)) in res {
            let hex_h = hex::encode(hash_bytes);
            merged
                .entry(hex_h)
                .and_modify(|e| {
                    e.0 = e.0.max(s);
                    e.1 = e.1.max(l);
                })
                .or_insert((s, l));
        }
    }
    if merged.is_empty() {
        return Vec::new();
    }

    let mut updates = Vec::new();
    for it in items.iter_mut() {
        let Some(ref ih) = it.info_hash else {
            continue;
        };
        if let Some(&(s, l)) = merged.get(ih) {
            if s > 0 || l > 0 || it.swarm_stats_unknown {
                it.seeders = it.seeders.max(s);
                it.leechers = it.leechers.max(l);
                it.swarm_stats_unknown = false;
                it.health_score = compute_health_score_ext(
                    it.seeders,
                    it.leechers,
                    it.sources.len(),
                    it.verified,
                    it.suspicious,
                    false,
                );
                updates.push((ih.clone(), it.seeders, it.leechers, it.health_score));
            }
        }
    }
    updates
}

fn merge_provider_stats(dst: &mut Vec<ProviderSearchStat>, extra: Vec<ProviderSearchStat>) {
    for s in extra {
        if let Some(existing) = dst.iter_mut().find(|d| d.provider_id == s.provider_id) {
            existing.ok = existing.ok || s.ok;
            existing.result_count += s.result_count;
            existing.elapsed_ms = existing.elapsed_ms.max(s.elapsed_ms);
            if existing.ok {
                existing.error = None;
            } else if existing.error.is_none() {
                existing.error = s.error;
            }
        } else {
            dst.push(s);
        }
    }
}

/// Full concurrent meta-search fan-out across enabled built-in free providers, Torznab endpoints, and Cardigann YAMLs.
pub async fn search_all_sources(
    builtin_providers: &[BuiltinProviderConfig],
    torznab_indexers: &[TorznabIndexerConfig],
    cardigann_yamls: &[String],
    req: &SearchQueryRequest,
    bound_interface: Option<String>,
    global_proxy: Option<String>,
) -> SearchResponse {
    let pool = std::sync::Arc::new(SearchHttpPool::new());
    search_all_sources_with_pool(
        &pool,
        builtin_providers,
        torznab_indexers,
        cardigann_yamls,
        req,
        bound_interface,
        global_proxy,
    )
    .await
}

/// Progressive streaming meta-search fan-out: emits `SearchStreamEvent::Batch` as each
/// engine completes, `SearchStreamEvent::SwarmEnriched` if BEP-15 UDP scrape resolves unknown
/// swarms, and returns the final `SearchResponse`.
#[allow(clippy::too_many_arguments)]
pub async fn search_all_sources_stream<F>(
    pool: &std::sync::Arc<SearchHttpPool>,
    builtin_providers: &[BuiltinProviderConfig],
    torznab_indexers: &[TorznabIndexerConfig],
    cardigann_yamls: &[String],
    req: &SearchQueryRequest,
    bound_interface: Option<String>,
    global_proxy: Option<String>,
    mut emit: F,
) -> SearchResponse
where
    F: FnMut(SearchStreamEvent),
{
    let started = Instant::now();
    let query_trimmed = req.query.trim().to_string();
    let category = req.category;
    let default_cap = if req.deep { 250 } else { 80 };
    let cap = req.limit_per_provider.unwrap_or(default_cap).clamp(10, 300);
    let plan = FetchPlan { deep: req.deep, cap };
    let sort_by = req.sort_by.as_deref().unwrap_or("relevance");
    let min_seeders = req.min_seeders.unwrap_or(0);

    if query_trimmed.is_empty() {
        let resp = SearchResponse {
            query: query_trimmed,
            category,
            total_raw_hits: 0,
            elapsed_ms: 0,
            cached: false,
            items: Vec::new(),
            provider_stats: Vec::new(),
            deep: req.deep,
            query_variants: Vec::new(),
        };
        emit(SearchStreamEvent::Done {
            response: resp.clone(),
        });
        return resp;
    }

    let direct_btih = detect_direct_btih(&query_trimmed);
    let direct_dn = if query_trimmed.to_ascii_lowercase().starts_with("magnet:") {
        extract_magnet_param(&query_trimmed, "dn")
    } else {
        None
    };

    let candidate_variants = if let Some(ref ih) = direct_btih {
        let mut v = vec![ih.clone()];
        if let Some(ref dn) = direct_dn {
            let folded = fold_search_text(dn);
            if !folded.is_empty() && folded != *ih {
                v.push(folded);
            }
        }
        v
    } else {
        build_query_variants(&query_trimmed)
    };

    let relevance_query = direct_dn.as_deref().unwrap_or(&query_trimmed);
    let mut executed_variants = Vec::new();
    let mut provider_stats = Vec::new();
    let mut raw_items = Vec::new();

    let mut score_and_emit = |stat: ProviderSearchStat,
                              mut batch: Vec<SearchResultItem>,
                              provider_stats: &mut Vec<ProviderSearchStat>,
                              raw_items: &mut Vec<SearchResultItem>| {
        for item in &mut batch {
            if direct_btih.as_deref().is_some()
                && item.info_hash.as_deref() == direct_btih.as_deref()
            {
                item.relevance = 100;
            } else {
                item.relevance = compute_relevance(relevance_query, &item.title);
            }
        }
        let had_items = !batch.is_empty();
        merge_provider_stats(provider_stats, vec![stat.clone()]);
        raw_items.extend(batch);
        if had_items || !stat.ok {
            let ranked = deduplicate_and_rank_results(raw_items.clone(), sort_by, min_seeders);
            emit(SearchStreamEvent::Batch {
                provider_stat: stat,
                provider_stats: provider_stats.clone(),
                items: ranked,
                total_raw_hits: raw_items.len(),
                elapsed_ms: started.elapsed().as_millis() as u64,
            });
        }
    };

    let mut set = tokio::task::JoinSet::new();
    if req.deep && candidate_variants.len() > 1 {
        for vq in &candidate_variants {
            executed_variants.push(vq.clone());
            spawn_fanout_tasks(
                &mut set,
                pool,
                builtin_providers,
                torznab_indexers,
                cardigann_yamls,
                vq,
                category,
                plan,
                bound_interface.as_deref(),
                global_proxy.as_deref(),
            );
        }
    } else {
        let primary = &candidate_variants[0];
        executed_variants.push(primary.clone());
        spawn_fanout_tasks(
            &mut set,
            pool,
            builtin_providers,
            torznab_indexers,
            cardigann_yamls,
            primary,
            category,
            plan,
            bound_interface.as_deref(),
            global_proxy.as_deref(),
        );
    }

    while let Some(res) = set.join_next().await {
        if let Ok((stat, batch)) = res {
            score_and_emit(stat, batch, &mut provider_stats, &mut raw_items);
        }
    }

    if !(req.deep && candidate_variants.len() > 1)
        && raw_items.is_empty()
        && candidate_variants.len() > 1
    {
        let fallback = &candidate_variants[1];
        executed_variants.push(fallback.clone());
        let mut fb_set = tokio::task::JoinSet::new();
        spawn_fanout_tasks(
            &mut fb_set,
            pool,
            builtin_providers,
            torznab_indexers,
            cardigann_yamls,
            fallback,
            category,
            plan,
            bound_interface.as_deref(),
            global_proxy.as_deref(),
        );
        while let Some(res) = fb_set.join_next().await {
            if let Ok((stat, batch)) = res {
                score_and_emit(stat, batch, &mut provider_stats, &mut raw_items);
            }
        }
    }

    if let Some(ref ih) = direct_btih {
        let has_exact = raw_items
            .iter()
            .any(|it| it.info_hash.as_deref() == Some(ih.as_str()));
        if !has_exact {
            let title = direct_dn
                .clone()
                .unwrap_or_else(|| format!("Direct InfoHash {}", &ih[..12]));
            let existing = query_trimmed
                .to_ascii_lowercase()
                .starts_with("magnet:")
                .then_some(query_trimmed.as_str());
            let boosted = build_boosted_magnet(ih, &title, existing);
            raw_items.push(finalize_item(SearchResultItem {
                indexer_id: "direct_btih".to_string(),
                indexer_name: "Direct Magnet / InfoHash".to_string(),
                title,
                download_url: boosted.clone(),
                magnet_url: Some(boosted),
                info_hash: Some(ih.clone()),
                size_bytes: extract_magnet_param(&query_trimmed, "xl")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0),
                relevance: 100,
                ..Default::default()
            }));
        }
    }

    let has_proxy = global_proxy
        .as_deref()
        .is_some_and(|p| !p.trim().is_empty());
    let updates =
        enrich_swarm_counts_bep15(&mut raw_items, bound_interface.as_deref(), has_proxy).await;

    let total_raw_hits = raw_items.len();
    let items = deduplicate_and_rank_results(raw_items, sort_by, min_seeders);
    if !updates.is_empty() {
        emit(SearchStreamEvent::SwarmEnriched {
            items: items.clone(),
            elapsed_ms: started.elapsed().as_millis() as u64,
        });
    }

    let resp = SearchResponse {
        query: query_trimmed,
        category,
        total_raw_hits,
        elapsed_ms: started.elapsed().as_millis() as u64,
        cached: false,
        items,
        provider_stats,
        deep: req.deep,
        query_variants: executed_variants,
    };
    emit(SearchStreamEvent::Done {
        response: resp.clone(),
    });
    resp
}

pub async fn search_all_sources_with_pool(
    pool: &std::sync::Arc<SearchHttpPool>,
    builtin_providers: &[BuiltinProviderConfig],
    torznab_indexers: &[TorznabIndexerConfig],
    cardigann_yamls: &[String],
    req: &SearchQueryRequest,
    bound_interface: Option<String>,
    global_proxy: Option<String>,
) -> SearchResponse {
    let started = Instant::now();
    let query_trimmed = req.query.trim().to_string();
    let category = req.category;
    let default_cap = if req.deep { 250 } else { 80 };
    let cap = req.limit_per_provider.unwrap_or(default_cap).clamp(10, 300);
    let plan = FetchPlan { deep: req.deep, cap };
    let sort_by = req.sort_by.as_deref().unwrap_or("relevance");
    let min_seeders = req.min_seeders.unwrap_or(0);

    if query_trimmed.is_empty() {
        return SearchResponse {
            query: query_trimmed,
            category,
            total_raw_hits: 0,
            elapsed_ms: 0,
            cached: false,
            items: Vec::new(),
            provider_stats: Vec::new(),
            deep: req.deep,
            query_variants: Vec::new(),
        };
    }

    let direct_btih = detect_direct_btih(&query_trimmed);
    let direct_dn = if query_trimmed.to_ascii_lowercase().starts_with("magnet:") {
        extract_magnet_param(&query_trimmed, "dn")
    } else {
        None
    };

    let candidate_variants = if let Some(ref ih) = direct_btih {
        let mut v = vec![ih.clone()];
        if let Some(ref dn) = direct_dn {
            let folded = fold_search_text(dn);
            if !folded.is_empty() && folded != *ih {
                v.push(folded);
            }
        }
        v
    } else {
        build_query_variants(&query_trimmed)
    };

    let mut executed_variants = Vec::new();
    let mut provider_stats = Vec::new();
    let mut raw_items = Vec::new();

    if req.deep && candidate_variants.len() > 1 {
        executed_variants.extend(candidate_variants.clone());
        let passes = futures::future::join_all(candidate_variants.iter().map(|vq| {
            run_fanout_pass(
                pool,
                builtin_providers,
                torznab_indexers,
                cardigann_yamls,
                vq,
                category,
                plan,
                bound_interface.clone(),
                global_proxy.clone(),
            )
        }))
        .await;
        for (stats, items) in passes {
            merge_provider_stats(&mut provider_stats, stats);
            raw_items.extend(items);
        }
    } else {
        let primary = &candidate_variants[0];
        executed_variants.push(primary.clone());
        let (stats, items) = run_fanout_pass(
            pool,
            builtin_providers,
            torznab_indexers,
            cardigann_yamls,
            primary,
            category,
            plan,
            bound_interface.clone(),
            global_proxy.clone(),
        )
        .await;
        provider_stats = stats;
        raw_items = items;

        // Adaptive zero-hit fallback: retry with punctuation-folded query when the exact string missed.
        if raw_items.is_empty() && candidate_variants.len() > 1 {
            let fallback = &candidate_variants[1];
            executed_variants.push(fallback.clone());
            let (fb_stats, fb_items) = run_fanout_pass(
                pool,
                builtin_providers,
                torznab_indexers,
                cardigann_yamls,
                fallback,
                category,
                plan,
                bound_interface.clone(),
                global_proxy.clone(),
            )
            .await;
            merge_provider_stats(&mut provider_stats, fb_stats);
            raw_items.extend(fb_items);
        }
    }

    // If the user searched a magnet URI or info-hash directly and no index knew it, still offer a direct magnet grab.
    if let Some(ref ih) = direct_btih {
        let has_exact = raw_items
            .iter()
            .any(|it| it.info_hash.as_deref() == Some(ih.as_str()));
        if !has_exact {
            let title = direct_dn
                .clone()
                .unwrap_or_else(|| format!("Direct InfoHash {}", &ih[..12]));
            let existing = query_trimmed
                .to_ascii_lowercase()
                .starts_with("magnet:")
                .then_some(query_trimmed.as_str());
            let boosted = build_boosted_magnet(ih, &title, existing);
            raw_items.push(finalize_item(SearchResultItem {
                indexer_id: "direct_btih".to_string(),
                indexer_name: "Direct Magnet / InfoHash".to_string(),
                title,
                download_url: boosted.clone(),
                magnet_url: Some(boosted),
                info_hash: Some(ih.clone()),
                size_bytes: extract_magnet_param(&query_trimmed, "xl")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0),
                relevance: 100,
                ..Default::default()
            }));
        }
    }

    let relevance_query = direct_dn.as_deref().unwrap_or(&query_trimmed);
    for item in &mut raw_items {
        if direct_btih.as_deref().is_some()
            && item.info_hash.as_deref() == direct_btih.as_deref()
        {
            item.relevance = 100;
        } else {
            item.relevance = compute_relevance(relevance_query, &item.title);
        }
    }

    let has_proxy = global_proxy
        .as_deref()
        .is_some_and(|p| !p.trim().is_empty());
    let _ = enrich_swarm_counts_bep15(&mut raw_items, bound_interface.as_deref(), has_proxy).await;

    let total_raw_hits = raw_items.len();
    let items = deduplicate_and_rank_results(raw_items, sort_by, min_seeders);

    SearchResponse {
        query: query_trimmed,
        category,
        total_raw_hits,
        elapsed_ms: started.elapsed().as_millis() as u64,
        cached: false,
        items,
        provider_stats,
        deep: req.deep,
        query_variants: executed_variants,
    }
}

/// Legacy helper preserved for backward compatibility.
pub async fn search_all_indexers(
    torznab_indexers: &[TorznabIndexerConfig],
    cardigann_yamls: &[String],
    query: &str,
    bound_interface: Option<String>,
    global_proxy: Option<String>,
) -> Vec<SearchResultItem> {
    let req = SearchQueryRequest {
        query: query.to_string(),
        ..Default::default()
    };
    search_all_sources(
        &default_builtin_providers(),
        torznab_indexers,
        cardigann_yamls,
        &req,
        bound_interface,
        global_proxy,
    )
    .await
    .items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_torznab_xml_extracts_seeders_size_and_magnet() {
        let sample = r#"<?xml version="1.0" encoding="UTF-8"?>
        <rss version="2.0" xmlns:torznab="http://torznab.com/schemas/2015/feed">
          <channel>
            <item>
              <title>Ubuntu 26.04 LTS ARM64 Desktop ISO</title>
              <link>https://releases.ubuntu.com/26.04/ubuntu.iso.torrent</link>
              <size>5368709120</size>
              <torznab:attr name="seeders" value="412" />
              <torznab:attr name="peers" value="430" />
              <torznab:attr name="infohash" value="cab507494d02ebb1178b38f2e9d7be299c86b862" />
              <torznab:attr name="magneturl" value="magnet:?xt=urn:btih:cab507494d02ebb1178b38f2e9d7be299c86b862" />
            </item>
          </channel>
        </rss>"#;

        let items = parse_torznab_xml(sample, "prowlarr-1", "Ubuntu Mirror").unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Ubuntu 26.04 LTS ARM64 Desktop ISO");
        assert_eq!(items[0].seeders, 412);
        assert_eq!(items[0].leechers, 18);
        assert_eq!(items[0].size_bytes, 5_368_709_120);
        assert!(items[0].download_url.starts_with("magnet:?xt=urn:btih:"));
    }

    #[test]
    fn test_cardigann_json_extractor() {
        let yaml = r#"
id: archive-org
name: Internet Archive Public Domain
links:
  - https://archive.org
search:
  paths:
    - path: advancedsearch.php
      response:
        type: json
  rows:
    selector: response.docs
  fields:
    title:
      selector: title
    infohash:
      selector: btih
    size:
      selector: item_size
    seeders:
      selector: seeders
"#;
        let def: CardigannYamlDefinition = serde_yaml::from_str(yaml).unwrap();
        let json = r#"{"response":{"docs":[{"title":"Big Buck Bunny 4K","btih":"11223344556677889900aabbccddeeff00112233","item_size":945000000,"seeders":88}]}}"#;
        let items = extract_cardigann_json(&def, json).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].seeders, 88);
        assert!(items[0].download_url.contains("11223344556677889900aabbccddeeff00112233"));
    }

    #[test]
    fn test_default_builtin_providers_enables_all_fifteen_verified_engines() {
        let providers = default_builtin_providers();
        let ids: Vec<&str> = providers.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "knaben",
                "bitsearch",
                "torrents_csv",
                "apibay",
                "nyaa",
                "archive_org",
                "academic_torrents",
                "fosstorrents",
                "linuxtracker",
                "subsplease",
                "tokyotosho",
                "dmhy",
                "acg_rip",
                "mikan",
                "fitgirl",
            ]
        );
        assert!(providers.iter().all(|p| p.enabled));
    }

    #[test]
    fn test_reconcile_builtin_providers_preserves_toggles_and_appends_new_engines() {
        let legacy = vec![
            BuiltinProviderConfig {
                id: "knaben".to_string(),
                name: "Old Knaben Name".to_string(),
                enabled: false,
            },
            BuiltinProviderConfig {
                id: "nyaa".to_string(),
                name: "Nyaa".to_string(),
                enabled: true,
            },
            BuiltinProviderConfig {
                id: "removed_legacy_engine".to_string(),
                name: "Gone".to_string(),
                enabled: true,
            },
        ];
        let reconciled = reconcile_builtin_providers(&legacy);
        assert_eq!(reconciled.len(), 15);
        assert!(!reconciled.iter().find(|p| p.id == "knaben").unwrap().enabled);
        assert_eq!(
            reconciled.iter().find(|p| p.id == "knaben").unwrap().name,
            "Knaben Meta-Index"
        );
        assert!(reconciled.iter().find(|p| p.id == "nyaa").unwrap().enabled);
        assert!(reconciled.iter().find(|p| p.id == "academic_torrents").unwrap().enabled);
        assert!(reconciled.iter().find(|p| p.id == "fosstorrents").unwrap().enabled);
        assert!(reconciled.iter().find(|p| p.id == "linuxtracker").unwrap().enabled);
        assert!(reconciled.iter().find(|p| p.id == "fitgirl").unwrap().enabled);
        assert!(!reconciled.iter().any(|p| p.id == "removed_legacy_engine"));
    }

    #[test]
    fn test_base32_btih_decoding_and_direct_btih_detection() {
        // DMHY base32 hash `RZHII4NSE3RRD233HN3UO3XMPA2AKLN5` == hex `8e4e8471b226e311eb7b3b77476eec7834052dbd`
        let decoded = normalize_btih(Some("RZHII4NSE3RRD233HN3UO3XMPA2AKLN5"), None).unwrap();
        assert_eq!(decoded, "8e4e8471b226e311eb7b3b77476eec7834052dbd");

        let from_mag = detect_direct_btih(
            "magnet:?xt=urn:btih:VLJ3XGIWPFSZPFC3WRVIL2UCEQFHAW2B&dn=Frieren",
        )
        .unwrap();
        assert_eq!(from_mag.len(), 40);
        assert!(from_mag.chars().all(|c| c.is_ascii_hexdigit()));

        let boosted = build_boosted_magnet(
            &decoded,
            "Frieren",
            Some("magnet:?xt=urn:btih:RZHII4NSE3RRD233HN3UO3XMPA2AKLN5&dn=Frieren"),
        );
        assert!(boosted.contains(&format!("urn:btih:{decoded}")));
        assert!(detect_direct_btih("ubuntu 26.04").is_none());
    }

    #[test]
    fn test_query_folding_variants_relevance_and_best_match_sort() {
        assert_eq!(
            fold_search_text("Spider-Man: Ocean's Eleven (2026)"),
            "spider man oceans eleven 2026"
        );
        let variants = build_query_variants("Spider-Man: No Way Home");
        assert_eq!(
            variants,
            vec![
                "Spider-Man: No Way Home".to_string(),
                "spider man no way home".to_string(),
            ]
        );
        assert_eq!(build_query_variants("ubuntu"), vec!["ubuntu".to_string()]);

        let exact = compute_relevance("big buck bunny", "Big.Buck.Bunny.2008.1080p.x265");
        let partial = compute_relevance("big buck bunny", "Bunny.Girl.Senpai.1080p");
        assert_eq!(exact, 100);
        assert!(partial < 50);

        let a = SearchResultItem {
            title: "Bunny Girl Senpai".to_string(),
            seeders: 500,
            health_score: 85,
            relevance: partial,
            ..Default::default()
        };
        let b = SearchResultItem {
            title: "Big Buck Bunny 1080p".to_string(),
            seeders: 40,
            health_score: 62,
            relevance: exact,
            ..Default::default()
        };
        let mut list = vec![a, b];
        sort_search_items(&mut list, "relevance");
        assert_eq!(list[0].title, "Big Buck Bunny 1080p");
    }

    #[test]
    fn test_category_routing_filters_incompatible_niche_engines() {
        assert!(!provider_supports_category("subsplease", SearchCategory::Software));
        assert!(!provider_supports_category("fitgirl", SearchCategory::Anime));
        assert!(provider_supports_category("subsplease", SearchCategory::Anime));
        assert!(provider_supports_category("fitgirl", SearchCategory::Games));
        assert!(provider_supports_category("knaben", SearchCategory::Software));
    }

    #[test]
    fn test_parse_knaben_json_extracts_live_seeders_tracker_and_virus_flag() {
        let raw = r#"{
            "hits": [
                {
                    "title": "Ubuntu.26.04.2160p.HDR.HEVC-SLIP",
                    "hash": "DAFC8C076CA2F3ED376EEAE7C76A0D6BE2415C45",
                    "magnetUrl": "magnet:?xt=urn:btih:DAFC8C076CA2F3ED376EEAE7C76A0D6BE2415C45&dn=Ubuntu",
                    "bytes": 6517612871,
                    "seeders": 108,
                    "liveSeeders": 145,
                    "peers": 58,
                    "livePeers": 20,
                    "category": "PC / Unix",
                    "tracker": "1337x",
                    "date": "2026-04-25T15:35:00+00:00",
                    "details": "https://knaben.xyz/1337x/1",
                    "virusDetection": 0.12
                },
                {
                    "title": "Fake.Movie.2026.1080p.mkv.exe",
                    "hash": "1111222233334444555566667777888899990000",
                    "bytes": 1400000,
                    "seeders": 999,
                    "peers": 10,
                    "tracker": "TPB",
                    "virusDetection": 0.89
                }
            ]
        }"#;
        let items = parse_knaben_json(raw).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(
            items[0].info_hash.as_deref(),
            Some("dafc8c076ca2f3ed376eeae7c76a0d6be2415c45")
        );
        assert_eq!(items[0].seeders, 145);
        assert_eq!(items[0].leechers, 20);
        assert_eq!(items[0].indexer_name, "Knaben • 1337x");
        assert!(!items[0].suspicious);
        assert!(items[0].quality_tags.contains(&"4K".to_string()));
        assert!(items[0].quality_tags.contains(&"HDR".to_string()));
        assert!(items[0].quality_tags.contains(&"x265".to_string()));

        assert!(items[1].suspicious);
        assert_eq!(items[1].health_score, 0);
    }

    #[test]
    fn test_parse_bitsearch_torrents_csv_apibay_nyaa_and_archive_org() {
        let bitsearch_raw = r#"{
            "success": true,
            "results": [{
                "id": "abc123",
                "infohash": "2E5D3184BCAB91FEED65ADCC97C7C19B8C46DF51",
                "title": "Big Buck Bunny 1080p x265",
                "size": 2147483648,
                "category": 1,
                "seeders": 320,
                "leechers": 19,
                "verified": true,
                "updatedAt": "2026-07-22T20:45:12.821Z"
            }]
        }"#;
        let bs = parse_bitsearch_json(bitsearch_raw).unwrap();
        assert_eq!(bs.len(), 1);
        assert!(bs[0].verified);
        assert_eq!(bs[0].seeders, 320);

        let tcsv_raw = r#"{
            "torrents": [{
                "infohash": "2e5d3184bcab91feed65adcc97c7c19b8c46df51",
                "name": "Big Buck Bunny 1080p x265",
                "size_bytes": 2147483648,
                "created_unix": 1784214068,
                "seeders": 410,
                "leechers": 25
            }]
        }"#;
        let tc = parse_torrents_csv_json(tcsv_raw).unwrap();
        assert_eq!(tc.len(), 1);
        assert_eq!(tc[0].seeders, 410);
        assert_eq!(tc[0].created_unix, Some(1784214068));

        let apibay_empty = r#"[{"id":"0","name":"No results returned","info_hash":"0000000000000000000000000000000000000000","leechers":"0","seeders":"0","size":"0"}]"#;
        assert!(parse_apibay_json(apibay_empty).unwrap().is_empty());

        let apibay_hit = r#"[{"id":"59191690","name":"Debian 13 ARM64 DVD","info_hash":"2C6B6858D61DA9543D4231A71DB4B1C9264B0685","leechers":"11","seeders":"94","size":"3654957056","status":"vip","category":"303","added":"1752877231"}]"#;
        let ab = parse_apibay_json(apibay_hit).unwrap();
        assert_eq!(ab.len(), 1);
        assert!(ab[0].verified);
        assert_eq!(ab[0].seeders, 94);
        assert!(ab[0].quality_tags.contains(&"ARM64".to_string()));

        let nyaa_xml = r#"<rss xmlns:nyaa="https://nyaa.si/xmlns/nyaa" version="2.0"><channel><item>
            <title>[SubsPlease] Frieren - 01 (1080p) [ABCD].mkv</title>
            <link>https://nyaa.si/download/12345.torrent</link>
            <guid>https://nyaa.si/view/12345</guid>
            <pubDate>Tue, 03 Nov 2026 07:03:00 -0000</pubDate>
            <nyaa:seeders>512</nyaa:seeders>
            <nyaa:leechers>44</nyaa:leechers>
            <nyaa:infoHash>45008e48c8800b7d7643337b2e70a634e4c69f6a</nyaa:infoHash>
            <nyaa:category>Anime - English-translated</nyaa:category>
            <nyaa:size>1.5 GiB</nyaa:size>
            <nyaa:trusted>Yes</nyaa:trusted>
        </item></channel></rss>"#;
        let ny = parse_nyaa_rss(nyaa_xml).unwrap();
        assert_eq!(ny.len(), 1);
        assert_eq!(ny[0].seeders, 512);
        assert!(ny[0].verified);
        assert_eq!(ny[0].size_bytes, 1_610_612_736);

        let archive_raw = r#"{"response":{"docs":[{"identifier":"bbb_4k","title":"Big Buck Bunny Open Movie FLAC","btih":"0089b636b15775b06ab20b62fc949fc9772357a0","item_size":912345678,"mediatype":"movies"}]}}"#;
        let ar = parse_archive_org_json(archive_raw).unwrap();
        assert_eq!(ar.len(), 1);
        assert!(ar[0].verified);
        assert_eq!(ar[0].size_bytes, 912_345_678);
        assert_eq!(
            ar[0].download_url,
            "https://archive.org/download/bbb_4k/bbb_4k_archive.torrent"
        );
        assert_eq!(
            ar[0].info_hash.as_deref(),
            Some("0089b636b15775b06ab20b62fc949fc9772357a0")
        );
        assert!(ar[0].magnet_url.as_deref().is_some_and(|m| m.starts_with("magnet:?")));
    }

    #[test]
    fn test_parse_new_providers_subsplease_tokyotosho_dmhy_acgrip_mikan_fitgirl() {
        // SubsPlease
        assert!(parse_subsplease_json("[]").unwrap().is_empty());
        let sp_raw = r#"{
            "Sousou no Frieren S2 - 01": {
                "release_date": "Fri, 29 May 2026 17:05:35 +0000",
                "show": "Sousou no Frieren S2",
                "episode": "01",
                "downloads": [{
                    "res": "1080",
                    "magnet": "magnet:?xt=urn:btih:VLJ3XGIWPFSZPFC3WRVIL2UCEQFHAW2B&dn=%5BSubsPlease%5D%20Frieren%20-%2001%20(1080p)&xl=1450000000"
                }]
            }
        }"#;
        let sp = parse_subsplease_json(sp_raw).unwrap();
        assert_eq!(sp.len(), 1);
        assert!(sp[0].verified);
        assert_eq!(sp[0].size_bytes, 1_450_000_000);
        assert_eq!(sp[0].info_hash.as_deref().map(str::len), Some(40));
        assert!(sp[0].created_unix.is_some());

        // Tokyo Toshokan (skips Hentai, keeps Anime, extracts Size + Authorized + magnet)
        let tt_xml = r#"<rss version="2.0"><channel>
            <item>
                <category>Hentai (Manga)</category>
                <title>Skip Adult</title>
                <link>https://example.com/1.torrent</link>
                <description><![CDATA[<a href="magnet:?xt=urn:btih:BRFT6NXMLBWT5XQJ2BSUR35F6LNQX7FR">M</a>]]></description>
            </item>
            <item>
                <category>Anime</category>
                <title>Frieren Ep 01</title>
                <link><![CDATA[https://example.com/2.torrent]]></link>
                <description><![CDATA[<a href="magnet:?xt=urn:btih:BRFT6NXMLBWT5XQJ2BSUR35F6LNQX7FR">Magnet</a><br />Size: 1.25GB<br />Authorized: Yes<br />]]></description>
                <guid>https://www.tokyotosho.info/details.php?id=99</guid>
                <pubDate>Thu, 10 Dec 2026 00:06:24 GMT</pubDate>
            </item>
        </channel></rss>"#;
        let tt = parse_tokyotosho_rss(tt_xml).unwrap();
        assert_eq!(tt.len(), 1);
        assert_eq!(tt[0].title, "Frieren Ep 01");
        assert!(tt[0].verified);
        assert_eq!(tt[0].size_bytes, 1_342_177_280);
        // Zero-hit upstream response omits <rss><channel> and emits only `</channel>\n</rss>`
        assert!(parse_tokyotosho_rss("</channel>\n</rss>").unwrap().is_empty());
        assert!(parse_tokyotosho_rss("   ").unwrap().is_empty());

        // DMHY + Mikan share the exact same infohash (DMHY uses base32, Mikan uses hex filename!)
        let dmhy_xml = r#"<rss version="2.0"><channel><item>
            <title><![CDATA[[Sub] Frieren 29-38]]></title>
            <link>http://share.dmhy.org/topics/view/1.html</link>
            <pubDate>Sat, 17 Oct 2026 23:42:42 +0800</pubDate>
            <enclosure url="magnet:?xt=urn:btih:RZHII4NSE3RRD233HN3UO3XMPA2AKLN5&amp;dn=Frieren" type="application/x-bittorrent" />
        </item></channel></rss>"#;
        let dmhy = parse_dmhy_rss(dmhy_xml).unwrap();
        assert_eq!(dmhy.len(), 1);
        assert_eq!(
            dmhy[0].info_hash.as_deref(),
            Some("8e4e8471b226e311eb7b3b77476eec7834052dbd")
        );

        let mikan_xml = r#"<rss version="2.0"><channel><item>
            <link>https://mikanani.me/Home/Episode/8e4e8471b226e311eb7b3b77476eec7834052dbd</link>
            <title>[Sub] Frieren 29-38</title>
            <torrent xmlns="https://mikanani.me/0.1/"><contentLength>8160437760</contentLength><pubDate>2026-10-17T23:42:00</pubDate></torrent>
            <enclosure type="application/x-bittorrent" length="8160437760" url="https://mikanani.me/Download/20261017/8e4e8471b226e311eb7b3b77476eec7834052dbd.torrent" />
        </item></channel></rss>"#;
        let mikan = parse_mikan_rss(mikan_xml).unwrap();
        assert_eq!(mikan.len(), 1);
        assert_eq!(mikan[0].size_bytes, 8_160_437_760);
        assert!(mikan[0].created_unix.is_some());

        // Cross-engine deduplication merges DMHY + Mikan into 1 verified entry with both sources + size!
        let mut combined = Vec::new();
        combined.extend(dmhy);
        combined.extend(mikan);
        let merged = deduplicate_and_rank_results(combined, "relevance", 0);
        assert_eq!(merged.len(), 1);
        assert!(merged[0].verified);
        assert_eq!(merged[0].sources.len(), 2);
        assert_eq!(merged[0].size_bytes, 8_160_437_760);

        // ACG.RIP
        let acg_xml = r#"<rss version="2.0" xmlns:torrent="http://xmlns.ezrss.it/0.1/"><channel><item>
            <title>[Sub] Frieren 1080p</title>
            <link>https://acg.rip/t/365461</link>
            <pubDate>Sat, 17 Oct 2026 08:42:45 -0700</pubDate>
            <enclosure url="https://acg.rip/t/365461.torrent" type="application/x-bittorrent"/>
            <torrent:contentLength>8198506496</torrent:contentLength>
        </item></channel></rss>"#;
        let acg = parse_acg_rip_rss(acg_xml).unwrap();
        assert_eq!(acg.len(), 1);
        assert_eq!(acg[0].size_bytes, 8_198_506_496);
        assert_eq!(acg[0].download_url, "https://acg.rip/t/365461.torrent");

        // FitGirl Repacks (skips Updates Digest, parses Repack Size + magnet)
        let fg_xml = r#"<rss version="2.0" xmlns:content="http://purl.org/rss/1.0/modules/content/"><channel>
            <item><title>Updates Digest for November 29, 2026</title><link>https://fitgirl-repacks.site/u/</link><content:encoded><![CDATA[No game magnet]]></content:encoded></item>
            <item>
                <title>REKA: Deluxe Edition &#8211; v1.0.21</title>
                <link>https://fitgirl-repacks.site/reka/</link>
                <pubDate>Mon, 30 Nov 2026 02:31:09 +0000</pubDate>
                <content:encoded><![CDATA[Repack Size: <strong>1.2 GB</strong><a href="magnet:?xt=urn:btih:30AFD46AE9632EE649967E9694205AAD38031E21">Magnet</a>]]></content:encoded>
            </item>
        </channel></rss>"#;
        let fg = parse_fitgirl_rss(fg_xml).unwrap();
        assert_eq!(fg.len(), 1);
        assert!(fg[0].verified);
        assert_eq!(fg[0].size_bytes, 1_288_490_188);
        assert_eq!(
            fg[0].info_hash.as_deref(),
            Some("30afd46ae9632ee649967e9694205aad38031e21")
        );
    }

    #[test]
    fn test_deduplicate_and_rank_merges_same_btih_and_boosts_trackers() {
        let a = parse_bitsearch_json(r#"{"results":[{"infohash":"2E5D3184BCAB91FEED65ADCC97C7C19B8C46DF51","title":"Big Buck Bunny 1080p x265","size":2147483648,"seeders":320,"leechers":19,"verified":false}]}"#).unwrap();
        let b = parse_torrents_csv_json(r#"{"torrents":[{"infohash":"2e5d3184bcab91feed65adcc97c7c19b8c46df51","name":"Big Buck Bunny 1080p x265","size_bytes":2147483648,"created_unix":1784214068,"seeders":410,"leechers":25}]}"#).unwrap();

        let mut combined = Vec::new();
        combined.extend(a);
        combined.extend(b);

        let deduped = deduplicate_and_rank_results(combined, "seeders", 0);
        assert_eq!(deduped.len(), 1);
        assert_eq!(deduped[0].seeders, 410);
        assert_eq!(deduped[0].sources.len(), 2);
        assert!(
            deduped[0].verified,
            "Corroboration across >=2 independent engines marks verified"
        );
        assert!(deduped[0]
            .download_url
            .contains("tr=udp%3A%2F%2Ftracker.opentrackr.org"));
        assert!(deduped[0].health_score >= 70);
    }

    #[test]
    fn test_http_pool_circuit_breaker_opens_and_resets() {
        let pool = SearchHttpPool::new();
        assert!(pool.allow_provider("apibay").is_ok());

        pool.record_outcome("apibay", false, Some("HTTP 503"));
        pool.record_outcome("apibay", false, Some("HTTP 503"));
        assert!(pool.allow_provider("apibay").is_ok());

        pool.record_outcome("apibay", false, Some("HTTP 503"));
        let err = pool.allow_provider("apibay").unwrap_err();
        assert!(err.contains("Cooldown"));

        pool.reset_provider("apibay");
        assert!(pool.allow_provider("apibay").is_ok());
    }

    #[test]
    fn test_bep15_connect_and_scrape_packet_roundtrip() {
        let tx = 0x1234_5678;
        let conn_pkt = encode_bep15_connect(tx);
        assert_eq!(conn_pkt.len(), 16);

        let mut conn_resp = Vec::new();
        conn_resp.extend_from_slice(&0u32.to_be_bytes());
        conn_resp.extend_from_slice(&tx.to_be_bytes());
        conn_resp.extend_from_slice(&0xDEAD_BEEF_CAFE_BABEu64.to_be_bytes());
        let conn_id = parse_bep15_connect(&conn_resp, tx).unwrap();
        assert_eq!(conn_id, 0xDEAD_BEEF_CAFE_BABE);

        let h1 = [0xAAu8; 20];
        let h2 = [0xBBu8; 20];
        let scrape_req = encode_bep15_scrape(conn_id, tx + 1, &[h1, h2]);
        assert_eq!(scrape_req.len(), 16 + 40);

        let mut scrape_resp = Vec::new();
        scrape_resp.extend_from_slice(&2u32.to_be_bytes());
        scrape_resp.extend_from_slice(&(tx + 1).to_be_bytes());
        scrape_resp.extend_from_slice(&150u32.to_be_bytes()); // h1 seeders
        scrape_resp.extend_from_slice(&400u32.to_be_bytes()); // h1 completed
        scrape_resp.extend_from_slice(&22u32.to_be_bytes()); // h1 leechers
        scrape_resp.extend_from_slice(&45u32.to_be_bytes()); // h2 seeders
        scrape_resp.extend_from_slice(&90u32.to_be_bytes()); // h2 completed
        scrape_resp.extend_from_slice(&5u32.to_be_bytes()); // h2 leechers

        let parsed = parse_bep15_scrape(&scrape_resp, tx + 1, &[h1, h2]).unwrap();
        assert_eq!(parsed.get(&h1), Some(&(150, 22)));
        assert_eq!(parsed.get(&h2), Some(&(45, 5)));
    }

    #[test]
    fn test_cardigann_css_html_extractor_with_filters_and_seeders() {
        let yaml = r#"
id: sample-html
name: Sample HTML Index
links:
  - https://example.org
search:
  paths:
    - path: /search
  rows:
    selector: table.results tbody tr
  fields:
    title:
      selector: td.name a.title
      filters:
        - name: trim
        - name: replace
          args: ["[HOT]", ""]
    download:
      selector: td.dl a.torrent
      attribute: href
    magnet:
      selector: td.dl a.mag
      attribute: href
    size:
      selector: td.size
    seeders:
      selector: td.seeds
    leechers:
      selector: td.leeches
"#;
        let def: CardigannYamlDefinition = serde_yaml::from_str(yaml).unwrap();
        let html = r#"
        <table class="results"><tbody>
          <tr>
            <td class="name"><a class="title">  Ubuntu 26.04 ARM64 [HOT]  </a></td>
            <td class="dl">
              <a class="torrent" href="/dl/ubuntu.torrent">DL</a>
              <a class="mag" href="magnet:?xt=urn:btih:2E5D3184BCAB91FEED65ADCC97C7C19B8C46DF51">Mag</a>
            </td>
            <td class="size">3.5 GiB</td>
            <td class="seeds">1,240</td>
            <td class="leeches">35</td>
          </tr>
        </tbody></table>"#;
        let items = extract_cardigann_html(&def, "https://example.org", html);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Ubuntu 26.04 ARM64");
        assert_eq!(items[0].seeders, 1240);
        assert_eq!(items[0].leechers, 35);
        assert_eq!(items[0].size_bytes, 3_758_096_384);
        assert!(!items[0].swarm_stats_unknown);
        assert_eq!(
            items[0].info_hash.as_deref(),
            Some("2e5d3184bcab91feed65adcc97c7c19b8c46df51")
        );
    }

    #[test]
    fn test_canonical_origin_family_prevents_tpb_mirror_false_verification_and_dedups_hashless() {
        let knaben_tpb = parse_knaben_json(
            r#"{"hits":[{"title":"Debian 13 ISO","hash":"2E5D3184BCAB91FEED65ADCC97C7C19B8C46DF51","bytes":1000000,"seeders":50,"peers":5,"tracker":"TPB"}]}"#,
        )
        .unwrap();
        let apibay_tpb = parse_apibay_json(
            r#"[{"id":"1","name":"Debian 13 ISO","info_hash":"2e5d3184bcab91feed65adcc97c7c19b8c46df51","seeders":"60","leechers":"4","size":"1000000","status":"member","username":"linuxiso"}]"#,
        )
        .unwrap();
        assert_eq!(apibay_tpb[0].uploader.as_deref(), Some("linuxiso"));

        let mut combined = Vec::new();
        combined.extend(knaben_tpb);
        combined.extend(apibay_tpb);
        let deduped = deduplicate_and_rank_results(combined, "seeders", 0);
        assert_eq!(deduped.len(), 1);
        assert!(
            !deduped[0].verified,
            "Knaben TPB mirror + ApiBay must not falsely self-corroborate as verified"
        );

        // Hash-less items with identical folded title & MB size bucket deduplicate cleanly
        let h1 = finalize_item(SearchResultItem {
            indexer_id: "acg_rip".to_string(),
            indexer_name: "ACG.RIP".to_string(),
            title: "[Sub] Frieren - 01 (1080p)".to_string(),
            download_url: "https://acg.rip/t/1.torrent".to_string(),
            size_bytes: 1_500 * 1_048_576,
            swarm_stats_unknown: true,
            ..Default::default()
        });
        let h2 = finalize_item(SearchResultItem {
            indexer_id: "cardigann_1".to_string(),
            indexer_name: "MirrorRSS".to_string(),
            title: "Sub Frieren 01 1080p".to_string(),
            download_url: "https://mirror.example/1.torrent".to_string(),
            size_bytes: 1_500 * 1_048_576,
            seeders: 120,
            ..Default::default()
        });
        let merged_hl = deduplicate_and_rank_results(vec![h1, h2], "seeders", 0);
        assert_eq!(merged_hl.len(), 1);
        assert_eq!(merged_hl[0].seeders, 120);
        assert!(!merged_hl[0].swarm_stats_unknown);
        assert!(merged_hl[0].verified);
    }

    #[test]
    fn test_parse_academic_torrents_fosstorrents_and_linuxtracker() {
        // Academic Torrents XML catalog & category filtering
        let at_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
        <rss version="2.0"><channel>
          <item>
            <title>Deep Learning Book (PDF)</title>
            <category>Paper</category>
            <infohash>9c11420afbbb9000229d77ee0e1e6b128b94e20a</infohash>
            <link>https://academictorrents.com/details/9c11420afbbb9000229d77ee0e1e6b128b94e20a</link>
            <description>Open access textbook on neural networks.</description>
            <size>1047867</size>
          </item>
          <item>
            <title>MIT OpenCourseWare Algorithms Video Lectures</title>
            <category>Course</category>
            <infohash>98b2ebf6109ec6810b54ec51af66c401eaf243d8</infohash>
            <link>https://academictorrents.com/details/98b2ebf6109ec6810b54ec51af66c401eaf243d8</link>
            <size>5368709120</size>
          </item>
        </channel></rss>"#;
        let at_catalog = parse_academic_torrents_catalog(at_xml).unwrap();
        assert_eq!(at_catalog.len(), 2);
        assert!(at_catalog[0].item.verified);
        let at_books = search_catalog_entries(&at_catalog, "deep learning", 20, |e| {
            e.item.category.as_deref() == Some("Paper")
        });
        assert_eq!(at_books.len(), 1);
        assert_eq!(at_books[0].size_bytes, 1_047_867);

        // FOSS Torrents RSS & Games vs Software separation
        let game_feed = r#"<rss version="2.0"><channel><item>
            <title>[Game] - 0 A.D.</title>
            <link>https://fosstorrents.com/games/0ad/?ref=rss</link>
        </item></channel></rss>"#;
        let (slugs, names) = parse_fosstorrents_game_markers(game_feed);
        assert!(slugs.contains("0ad"));

        let foss_xml = r#"<rss version="2.0"><channel>
          <item>
            <title>0 A.D. 0.28.0 - macOS (aarch64)</title>
            <description>Torrent for 0ad - macOS (aarch64)</description>
            <link>https://fosstorrents.com/direct-files/0ad-0.28.0-macos-aarch64.dmg.torrent</link>
            <guid isPermaLink="false">fa375a9c7737cef3145285ac00bc5f60f4006e25a97ee4a94f991a8153ef22b9</guid>
            <pubDate>Wed, 11 Mar 2026 22:07:09 -0300</pubDate>
          </item>
          <item>
            <title>Debian 13.0 ARM64 Netinst</title>
            <description>Torrent for debian - arm64</description>
            <link>https://fosstorrents.com/direct-files/debian-13-arm64.iso.torrent</link>
          </item>
        </channel></rss>"#;
        let foss_catalog = parse_fosstorrents_catalog(foss_xml, &slugs, &names).unwrap();
        assert_eq!(foss_catalog.len(), 2);
        assert!(foss_catalog[0].is_game);
        assert!(!foss_catalog[1].is_game);
        assert!(foss_catalog[0].item.quality_tags.contains(&"ARM64".to_string()));
        let foss_games = search_catalog_entries(&foss_catalog, "0ad", 10, |e| e.is_game);
        assert_eq!(foss_games.len(), 1);
        assert_eq!(
            foss_games[0].download_url,
            "https://fosstorrents.com/direct-files/0ad-0.28.0-macos-aarch64.dmg.torrent"
        );

        // LinuxTracker HTML parser
        let lt_html = r#"<table><tbody><tr>
          <td class="torrent-name-cell">
            <a class="torrent-name" href="/torrents/dafc8c076ca2f3ed376eeae7c76a0d6be2415c45/">ubuntu-26.04-desktop-arm64.iso</a>
          </td>
          <td><span class="category-badge">Ubuntu</span></td>
          <td class="muted-cell">Oct 25, 2026</td>
          <td class="numeric muted-cell">6.1 GB</td>
          <td class="numeric seeds stat-stack"><strong>42</strong></td>
          <td class="numeric leeches stat-stack"><strong>3</strong></td>
        </tr></tbody></table>"#;
        let lt = parse_linuxtracker_html(lt_html);
        assert_eq!(lt.len(), 1);
        assert_eq!(lt[0].seeders, 42);
        assert_eq!(lt[0].leechers, 3);
        assert_eq!(lt[0].category.as_deref(), Some("Ubuntu"));
        assert!(lt[0].created_unix.is_some());
        assert_eq!(
            lt[0].download_url,
            "https://rss.linuxtracker.org/download/dafc8c076ca2f3ed376eeae7c76a0d6be2415c45.torrent"
        );
        assert!(lt[0].magnet_url.as_deref().is_some_and(|m| m.starts_with("magnet:?")));

        // Category routing for new providers
        assert!(provider_supports_category("academic_torrents", SearchCategory::Books));
        assert!(!provider_supports_category("academic_torrents", SearchCategory::Games));
        assert!(provider_supports_category("fosstorrents", SearchCategory::Games));
        assert!(!provider_supports_category("fosstorrents", SearchCategory::Books));
        assert!(provider_supports_category("linuxtracker", SearchCategory::Software));
        assert!(!provider_supports_category("linuxtracker", SearchCategory::Audio));
    }

    #[test]
    fn test_cardigann_v12_response_block_remove_and_filters() {
        let yaml = r#"
id: open-media-v12
name: Open Media Index
links:
  - https://example.org
search:
  paths:
    - path: search
      method: post
      inputs:
        q: "{{ .Query.Keywords }}"
  response:
    type: html
    rows:
      selector: table.list tr
      after: 1
    fields:
      title:
        selector: td.name
        remove: span.badge
      download:
        selector: td.dl a
        attribute: href
        filters:
          - name: querystring
            args: link
      infohash:
        selector: td.hash
        filters:
          - name: regexp
            args: "hash:([0-9a-fA-F]{40})"
      seeders:
        selector: td.peers
        filters:
          - name: split
            args: ["/", 0]
          - name: trim
"#;
        let summary = parse_cardigann_definition_summary(yaml).unwrap();
        assert_eq!(summary.id, "open-media-v12");
        assert_eq!(summary.name, "Open Media Index");

        let def: CardigannYamlDefinition = serde_yaml::from_str(yaml).unwrap();
        let html = r#"<table class="list">
          <tr><th>Header</th></tr>
          <tr>
            <td class="name">Big Buck Bunny <span class="badge">FEATURED</span> 1080p</td>
            <td class="dl"><a href="/redir?link=https%3A%2F%2Fexample.org%2Fbbb.torrent">DL</a></td>
            <td class="hash">hash:2E5D3184BCAB91FEED65ADCC97C7C19B8C46DF51</td>
            <td class="peers">180 / 12</td>
          </tr>
        </table>"#;
        let items = extract_cardigann_html(&def, "https://example.org", html);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Big Buck Bunny 1080p");
        assert_eq!(items[0].seeders, 180);
        assert_eq!(
            items[0].info_hash.as_deref(),
            Some("2e5d3184bcab91feed65adcc97c7c19b8c46df51")
        );
    }

    #[tokio::test]
    #[ignore = "live network smoke verification across all 15 public providers"]
    async fn test_live_twelve_engine_fanout_smoke() {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        for (q, cat) in [
            ("ubuntu", SearchCategory::All),
            ("frieren", SearchCategory::Anime),
            ("witcher", SearchCategory::Games),
        ] {
            let resp = search_all_sources(
                &default_builtin_providers(),
                &[],
                &[],
                &SearchQueryRequest {
                    query: q.to_string(),
                    category: cat,
                    sort_by: Some("relevance".to_string()),
                    min_seeders: Some(0),
                    limit_per_provider: Some(30),
                    deep: false,
                },
                None,
                None,
            )
            .await;

            println!("=== Query '{q}' ({cat:?}) ===");
            for st in &resp.provider_stats {
                println!(
                    "Provider {:<18} ok={:<5} hits={:<3} elapsed={}ms err={:?}",
                    st.provider_name, st.ok, st.result_count, st.elapsed_ms, st.error
                );
            }
            println!(
                "Total raw={} -> deduplicated={} in {}ms",
                resp.total_raw_hits,
                resp.items.len(),
                resp.elapsed_ms
            );
            assert!(
                !resp.items.is_empty(),
                "Expected live results from 12-engine fanout for '{q}'"
            );
        }
    }
}
