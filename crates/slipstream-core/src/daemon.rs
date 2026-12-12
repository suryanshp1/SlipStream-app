//! Persistent Headless-Capable Slipstream Daemon Orchestrator.
//!
//! Coordinates:
//! - `TorrentEngine` (`LibrqbitEngine`)
//! - Smart VPN Sentinel (`slipstream-net` + `SCDynamicStore` + `NSWorkspaceDidWakeNotification`)
//! - MacBook Power, Thermal & Low-Disk Guard (`IOPMAssertion` + `statvfs`)
//! - Download Quarantine & Malware File-Tree Shield (`com.apple.quarantine`)
//! - Zero-Python Search (Torznab + Cardigann YAML) & RSS / Watch-Folder / Alt-Speed Automation
//! - 4 Hz Viewport-Scoped Delta Telemetry Snapshots (`tauri::ipc::Channel`)
//! - Zero Paywalls, Zero Ads, Zero Telemetry (100% Free Forever).

use std::{
    collections::{HashMap, HashSet, VecDeque},
    os::unix::io::AsRawFd,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU16, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use anyhow::{bail, Result};
use base64::Engine;
use librqbit::EncryptionMode;
use parking_lot::RwLock;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use slipstream_net::{
    inspect_macos_dns, list_network_interfaces, resolve_active_vpn_interface,
    run_leak_diagnostics, spawn_network_and_wake_monitors, NetworkInterfaceInfo, SentinelEvent,
    ShieldStatus, VpnDiagnostics, VpnMode,
};
use tracing::{info, warn};

use crate::{
    automation::{
        evaluate_rss_rule, run_post_download_hook, scan_watch_folder, AltSpeedSchedule, RssRule,
    },
    engine::{AddRequest, EngineConfig, LibrqbitEngine, TorrentEngine, TorrentSummary},
    power::{evaluate_guards, PowerAndDiskStatus, PowerAssertionManager, PowerDiskConfig},
    search::{
        deduplicate_and_rank_results, default_builtin_providers, filter_and_sort_cached_items,
        query_apibay_trending, reconcile_builtin_providers, search_all_sources_stream,
        search_all_sources_with_pool, test_torznab_indexer as probe_torznab_indexer,
        BuiltinProviderConfig, SearchCategory, SearchHttpPool, SearchQueryRequest, SearchResponse,
        SearchResultItem, SearchStreamEvent, TorznabIndexerConfig,
    },
    security::stamp_quarantine_paths,
    services::{start_localhost_http_server, start_unix_socket_server},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    pub download_dir: String,
    pub listen_port: u16,
    pub localhost_http_port: u16,
    pub vpn_mode: VpnMode,
    pub encryption_mode: EncryptionMode,
    pub enable_dht: bool,
    pub enable_lsd: bool,
    pub enable_upnp: bool,
    pub ipv4_only: bool,
    pub socks5_proxy_url: Option<String>,
    pub blocklist_url: Option<String>,
    pub peer_limit: usize,
    pub download_limit_kbps: u64,
    pub upload_limit_kbps: u64,
    pub alt_speed_manual_active: bool,
    pub alt_speed_schedule: AltSpeedSchedule,
    pub power_disk: PowerDiskConfig,
    pub qbit_api_enabled: bool,
    pub watch_folder: Option<String>,
    pub post_download_hook: Option<String>,
    pub preferred_player: String, // "iina" | "vlc"
    #[serde(default = "default_stop_seeding_on_complete")]
    pub stop_seeding_on_complete: bool,
    #[serde(default)]
    pub max_seed_ratio_enabled: bool,
    #[serde(default = "default_max_seed_ratio")]
    pub max_seed_ratio: f64,
    #[serde(default = "default_builtin_providers")]
    pub builtin_providers: Vec<BuiltinProviderConfig>,
    pub torznab_indexers: Vec<TorznabIndexerConfig>,
    pub cardigann_yamls: Vec<String>,
    pub rss_rules: Vec<RssRule>,
}

fn default_stop_seeding_on_complete() -> bool {
    true
}

fn default_max_seed_ratio() -> f64 {
    1.0
}

impl AppSettings {
    pub fn default_for_home() -> Self {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
        let downloads = PathBuf::from(&home).join("Downloads");
        Self {
            download_dir: downloads.to_string_lossy().into_owned(),
            listen_port: 51413,
            localhost_http_port: 51414,
            vpn_mode: VpnMode::Off,
            encryption_mode: EncryptionMode::Prefer,
            enable_dht: true,
            enable_lsd: true,
            enable_upnp: true,
            ipv4_only: false,
            socks5_proxy_url: None,
            blocklist_url: None,
            peer_limit: 128,
            download_limit_kbps: 0,
            upload_limit_kbps: 0,
            alt_speed_manual_active: false,
            alt_speed_schedule: AltSpeedSchedule::default(),
            power_disk: PowerDiskConfig::default(),
            qbit_api_enabled: true,
            watch_folder: None,
            post_download_hook: None,
            preferred_player: "iina".to_string(),
            stop_seeding_on_complete: true,
            max_seed_ratio_enabled: false,
            max_seed_ratio: 1.0,
            builtin_providers: default_builtin_providers(),
            torznab_indexers: Vec::new(),
            cardigann_yamls: Vec::new(),
            rss_rules: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkTransparencyReport {
    pub analytics_or_telemetry_endpoints: Vec<String>,
    pub ad_networks_or_paywalls: Vec<String>,
    pub outbound_non_bittorrent_summary: Vec<String>,
}

/// Compact 4 Hz (250 ms) telemetry snapshot streamed over `tauri::ipc::Channel`
/// strictly while the main window is open (0% serialization overhead in background Menu Bar mode).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelemetrySnapshot {
    pub total_torrents: usize,
    pub active_downloads: usize,
    pub seeding_count: usize,
    #[serde(default)]
    pub completed_count: usize,
    pub paused_count: usize,
    pub global_download_bps: u64,
    pub global_upload_bps: u64,
    pub down_sparkline: Vec<u64>,
    pub up_sparkline: Vec<u64>,
    pub alt_speed_engaged: bool,
    pub shield_status: ShieldStatus,
    pub bound_vpn_interface: Option<String>,
    pub dns_warning: Option<String>,
    pub power_disk: PowerAndDiskStatus,
    pub localhost_http_port: u16,
    #[serde(default)]
    pub viewport_start: usize,
    pub torrents: Vec<TorrentSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaemonUiEvent {
    FocusWindow,
    OpenInput(String),
}

/// Normalizes a `magnet:`, `slipstream:`, `file://`, or `.torrent` filesystem argument into a
/// clean intake target string (`magnet:...`, `https://...`, or `/path/to/file.torrent`).
pub fn normalize_open_target(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("magnet:") || lower.starts_with("http://") || lower.starts_with("https://") {
        return Some(trimmed.to_string());
    }
    if lower.starts_with("slipstream://") {
        if let Ok(parsed) = url::Url::parse(trimmed) {
            if let Some((_, val)) = parsed
                .query_pairs()
                .find(|(k, _)| matches!(k.as_ref(), "url" | "uri" | "magnet" | "target"))
            {
                let inner = val.trim();
                if !inner.is_empty() {
                    return Some(inner.to_string());
                }
            }
            let rest = trimmed.trim_start_matches("slipstream://").trim_start_matches('/');
            if rest.to_ascii_lowercase().starts_with("magnet:") {
                return Some(rest.to_string());
            }
        }
        return None;
    }
    if lower.starts_with("file://") {
        if let Ok(parsed) = url::Url::parse(trimmed) {
            if let Ok(path) = parsed.to_file_path() {
                if path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("torrent"))
                {
                    return Some(path.to_string_lossy().into_owned());
                }
            }
        }
        return None;
    }
    if lower.ends_with(".torrent") {
        return Some(trimmed.to_string());
    }
    None
}

pub struct SlipstreamDaemon {
    app_data_dir: PathBuf,
    _lock_file: std::fs::File,
    ui_events: tokio::sync::broadcast::Sender<DaemonUiEvent>,
    settings: RwLock<AppSettings>,
    engine: Arc<LibrqbitEngine>,
    power_mgr: PowerAssertionManager,
    shield_status: RwLock<ShieldStatus>,
    bound_interface: RwLock<Option<String>>,
    dns_warning: RwLock<Option<String>>,
    last_power_disk: RwLock<PowerAndDiskStatus>,
    down_sparkline: RwLock<VecDeque<u64>>,
    up_sparkline: RwLock<VecDeque<u64>>,
    categories: RwLock<HashMap<String, String>>,
    rss_seen: RwLock<HashSet<String>>,
    search_cache: RwLock<HashMap<String, (Instant, SearchResponse)>>,
    search_pool: Arc<SearchHttpPool>,
    search_inflight: tokio::sync::Mutex<
        HashMap<String, Arc<tokio::sync::watch::Sender<Option<SearchResponse>>>>,
    >,
    stream_token: String,
    qbit_token: String,
    http_port: AtomicU16,
    low_disk_auto_paused: AtomicBool,
    auto_paused_seeding: RwLock<HashSet<String>>,
}

impl SlipstreamDaemon {
    pub async fn boot(app_data_dir: Option<PathBuf>) -> Result<Arc<Self>> {
        // Install rustls ring crypto provider once at startup to eliminate macOS ARM64 aws-lc-rs TLS deadlocks (PRD Section 4.3).
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();

        let data_dir = app_data_dir.unwrap_or_else(|| {
            let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("com.slipstream.app")
        });
        std::fs::create_dir_all(&data_dir)?;

        // Acquire an exclusive non-blocking flock so two daemon processes never share session.json or clobber ipc.sock.
        let lock_path = data_dir.join("daemon.lock");
        let lock_file = std::fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .open(&lock_path)?;
        let rc = unsafe { libc::flock(lock_file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc != 0 {
            let err = std::io::Error::last_os_error();
            bail!(
                "Another Slipstream daemon instance is already running for {:?} ({})",
                data_dir,
                err
            );
        }

        let settings_file = data_dir.join("settings.json");
        let mut settings: AppSettings = if settings_file.exists() {
            std::fs::read_to_string(&settings_file)
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_else(AppSettings::default_for_home)
        } else {
            let s = AppSettings::default_for_home();
            let _ = std::fs::write(&settings_file, serde_json::to_string_pretty(&s).unwrap_or_default());
            s
        };
        let reconciled = reconcile_builtin_providers(&settings.builtin_providers);
        if reconciled != settings.builtin_providers {
            settings.builtin_providers = reconciled;
            if let Ok(json) = serde_json::to_string_pretty(&settings) {
                let _ = std::fs::write(&settings_file, json);
            }
        }

        // Resolve initial VPN interface state before opening any BitTorrent socket
        let (initial_iface, initial_shield, start_halted) =
            match resolve_active_vpn_interface(&settings.vpn_mode).await {
                Ok(Some(iface)) => (
                    Some(iface.name),
                    ShieldStatus::LockedVerified,
                    false,
                ),
                Ok(None) => (None, ShieldStatus::Unlocked, false),
                Err(e) => {
                    warn!("Startup VPN Sentinel fail-closed: {e}");
                    (None, ShieldStatus::HaltedBlocked, true)
                }
            };

        let engine_cfg = Self::make_engine_config(&settings, &data_dir, initial_iface.clone());
        let engine = if start_halted {
            LibrqbitEngine::start_halted(engine_cfg)?
        } else {
            LibrqbitEngine::start(engine_cfg).await?
        };

        // Generate distinct 256-bit random tokens: stream_token for HTTP 206 media URLs,
        // qbit_token for /api/v2/auth/login SID cookies so *arr clients never learn stream_token.
        let mut tok_bytes = [0u8; 32];
        rand::rng().fill_bytes(&mut tok_bytes);
        let stream_token = hex::encode(tok_bytes);
        rand::rng().fill_bytes(&mut tok_bytes);
        let qbit_token = hex::encode(tok_bytes);

        let pm = PowerAssertionManager::new();
        let initial_pd = evaluate_guards(
            &pm,
            &settings.power_disk,
            &PathBuf::from(&settings.download_dir),
            false,
        )
        .await;

        let mut default_cats = HashMap::new();
        default_cats.insert("tv-sonarr".to_string(), String::new());
        default_cats.insert("radarr".to_string(), String::new());
        default_cats.insert("movies".to_string(), String::new());
        default_cats.insert("linux".to_string(), String::new());

        let (ui_events, _) = tokio::sync::broadcast::channel(32);

        let daemon = Arc::new(Self {
            app_data_dir: data_dir.clone(),
            _lock_file: lock_file,
            ui_events,
            settings: RwLock::new(settings.clone()),
            engine,
            power_mgr: pm,
            shield_status: RwLock::new(initial_shield),
            bound_interface: RwLock::new(initial_iface),
            dns_warning: RwLock::new(None),
            last_power_disk: RwLock::new(initial_pd),
            down_sparkline: RwLock::new(VecDeque::from(vec![0; 60])),
            up_sparkline: RwLock::new(VecDeque::from(vec![0; 60])),
            categories: RwLock::new(default_cats),
            rss_seen: RwLock::new(HashSet::new()),
            search_cache: RwLock::new(HashMap::new()),
            search_pool: Arc::new(SearchHttpPool::new()),
            search_inflight: tokio::sync::Mutex::new(HashMap::new()),
            stream_token,
            qbit_token,
            http_port: AtomicU16::new(settings.localhost_http_port),
            low_disk_auto_paused: AtomicBool::new(false),
            auto_paused_seeding: RwLock::new(HashSet::new()),
        });

        // Start External Ecosystem Plane: HTTP 206 media server + qBittorrent v2 API + 0600 Unix socket
        let bound_port = start_localhost_http_server(daemon.clone(), settings.localhost_http_port).await?;
        daemon.http_port.store(bound_port, Ordering::Relaxed);

        let sock_path = data_dir.join("ipc.sock");
        if let Err(e) = start_unix_socket_server(daemon.clone(), sock_path.clone()) {
            warn!(path = ?sock_path, "Could not bind Unix domain socket at data_dir: {e}");
        }

        // Spawn background watchdogs
        Self::spawn_vpn_sentinel_loop(daemon.clone());
        Self::spawn_housekeeping_loop(daemon.clone());

        Ok(daemon)
    }

    fn make_engine_config(
        settings: &AppSettings,
        data_dir: &PathBuf,
        bind_interface: Option<String>,
    ) -> EngineConfig {
        let alt = settings.alt_speed_manual_active || settings.alt_speed_schedule.should_engage_now();
        let down_kbps = if alt {
            settings.alt_speed_schedule.alt_download_kbps
        } else {
            settings.download_limit_kbps
        };
        let up_kbps = if alt {
            settings.alt_speed_schedule.alt_upload_kbps
        } else {
            settings.upload_limit_kbps
        };

        EngineConfig {
            download_dir: PathBuf::from(&settings.download_dir),
            persistence_dir: data_dir.join("session"),
            bind_interface,
            listen_port: settings.listen_port,
            enable_dht: settings.enable_dht,
            enable_lsd: settings.enable_lsd,
            enable_upnp: settings.enable_upnp,
            ipv4_only: settings.ipv4_only,
            socks5_proxy_url: settings.socks5_proxy_url.clone(),
            encryption_mode: settings.encryption_mode,
            download_limit_bps: (down_kbps > 0).then(|| (down_kbps.saturating_mul(1024)) as u32),
            upload_limit_bps: (up_kbps > 0).then(|| (up_kbps.saturating_mul(1024)) as u32),
            blocklist_url: settings.blocklist_url.clone(),
            peer_limit: settings.peer_limit,
        }
    }

    pub fn engine(&self) -> &Arc<LibrqbitEngine> {
        &self.engine
    }

    pub fn settings(&self) -> AppSettings {
        self.settings.read().clone()
    }

    pub fn stream_token(&self) -> &str {
        &self.stream_token
    }

    pub fn qbit_token(&self) -> &str {
        &self.qbit_token
    }

    pub fn subscribe_ui_events(&self) -> tokio::sync::broadcast::Receiver<DaemonUiEvent> {
        self.ui_events.subscribe()
    }

    pub fn emit_ui_event(&self, event: DaemonUiEvent) {
        let _ = self.ui_events.send(event);
    }

    pub fn http_port(&self) -> u16 {
        self.http_port.load(Ordering::Relaxed)
    }

    pub fn shield_status(&self) -> ShieldStatus {
        *self.shield_status.read()
    }

    pub fn categories(&self) -> HashMap<String, String> {
        self.categories.read().clone()
    }

    pub fn upsert_category(&self, name: String, save_path: String) {
        self.categories.write().insert(name, save_path);
    }

    pub fn network_transparency_report(&self) -> NetworkTransparencyReport {
        NetworkTransparencyReport {
            analytics_or_telemetry_endpoints: Vec::new(),
            ad_networks_or_paywalls: Vec::new(),
            outbound_non_bittorrent_summary: vec![
                "Zero analytics, zero telemetry, zero crash-reporting beacons, zero ad SDKs, zero license servers (100% Free & Open Forever).".to_string(),
                "VPN Leak Diagnostics (only when manually clicked by user): GET https://api.ipify.org bound to active utun interface.".to_string(),
                "Built-in public search engines (Knaben, Bitsearch, Torrents-CSV, ApiBay, Nyaa, Internet Archive, Academic Torrents, FOSS Torrents, LinuxTracker, SubsPlease, Tokyo Toshokan, DMHY, ACG.RIP, Mikan, FitGirl Repacks — each individually toggleable) + user Torznab / Cardigann / RSS feeds + optional BEP-15 UDP tracker swarm scrape (tracker.opentrackr.org, open.stealth.si): queried strictly on user search over active IP_BOUND_IF VPN interface (UDP scrape disabled when SOCKS5 proxy or kill-switch is active).".to_string(),
            ],
        }
    }

    pub fn list_interfaces(&self) -> Result<Vec<NetworkInterfaceInfo>> {
        list_network_interfaces()
    }

    pub async fn run_vpn_diagnostics(&self) -> VpnDiagnostics {
        let mode = self.settings.read().vpn_mode.clone();
        let diag = run_leak_diagnostics(&mode).await;
        *self.shield_status.write() = diag.shield_status;
        *self.dns_warning.write() = diag.dns_report.warning.clone();
        diag
    }

    pub async fn toggle_alt_speed(&self) -> bool {
        let new_state = {
            let mut s = self.settings.write();
            s.alt_speed_manual_active = !s.alt_speed_manual_active;
            self.persist_settings_locked(&s);
            s.alt_speed_manual_active
        };
        self.apply_effective_rate_limits().await;
        new_state
    }

    async fn apply_effective_rate_limits(&self) {
        let (down_bps, up_bps) = {
            let s = self.settings.read();
            let alt = s.alt_speed_manual_active || s.alt_speed_schedule.should_engage_now();
            let d = if alt {
                s.alt_speed_schedule.alt_download_kbps
            } else {
                s.download_limit_kbps
            };
            let u = if alt {
                s.alt_speed_schedule.alt_upload_kbps
            } else {
                s.upload_limit_kbps
            };
            (
                (d > 0).then(|| (d.saturating_mul(1024)) as u32),
                (u > 0).then(|| (u.saturating_mul(1024)) as u32),
            )
        };
        self.engine.update_rate_limits(down_bps, up_bps).await;
    }

    pub async fn update_settings(&self, updated: AppSettings) -> Result<AppSettings> {
        let (needs_session_rebind, seeding_policy_tightened) = {
            let prev = self.settings.read();
            let rebind = prev.vpn_mode != updated.vpn_mode
                || prev.listen_port != updated.listen_port
                || prev.encryption_mode != updated.encryption_mode
                || prev.enable_dht != updated.enable_dht
                || prev.enable_lsd != updated.enable_lsd
                || prev.enable_upnp != updated.enable_upnp
                || prev.ipv4_only != updated.ipv4_only
                || prev.socks5_proxy_url != updated.socks5_proxy_url
                || prev.download_dir != updated.download_dir
                || prev.blocklist_url != updated.blocklist_url;
            let tightened = (!prev.stop_seeding_on_complete && updated.stop_seeding_on_complete)
                || (!prev.max_seed_ratio_enabled && updated.max_seed_ratio_enabled)
                || (updated.max_seed_ratio_enabled
                    && prev.max_seed_ratio_enabled
                    && updated.max_seed_ratio < prev.max_seed_ratio);
            (rebind, tightened)
        };

        {
            let prev = self.settings.read();
            for p in &updated.builtin_providers {
                if p.enabled
                    && prev
                        .builtin_providers
                        .iter()
                        .any(|old| old.id == p.id && !old.enabled)
                {
                    self.search_pool.reset_provider(&p.id);
                }
            }
        }
        {
            let mut s = self.settings.write();
            *s = updated.clone();
            self.persist_settings_locked(&s);
        }
        self.search_cache.write().clear();
        if needs_session_rebind {
            self.search_pool.clear_clients();
        }

        if needs_session_rebind {
            self.reconcile_vpn_and_session(true).await;
        } else {
            self.apply_effective_rate_limits().await;
        }

        if seeding_policy_tightened {
            self.auto_paused_seeding.write().clear();
            let torrents = self.engine.list_torrents().await;
            self.enforce_seeding_policy_with(&torrents).await;
        }

        Ok(updated)
    }

    fn persist_settings_locked(&self, s: &AppSettings) {
        let path = self.app_data_dir.join("settings.json");
        if let Ok(json) = serde_json::to_string_pretty(s) {
            let _ = std::fs::write(path, json);
        }
    }

    fn compute_search_cache_key(
        &self,
        req: &SearchQueryRequest,
        builtin: &[BuiltinProviderConfig],
        torznab: &[TorznabIndexerConfig],
        yamls: &[String],
        bound: Option<&str>,
        proxy: Option<&str>,
    ) -> String {
        build_search_cache_key(req, builtin, torznab, yamls, bound, proxy)
    }

    pub fn search_pool(&self) -> &Arc<SearchHttpPool> {
        &self.search_pool
    }

    pub async fn test_torznab_indexer(&self, indexer: &TorznabIndexerConfig) -> Result<String> {
        if *self.shield_status.read() == ShieldStatus::HaltedBlocked {
            bail!(
                "VPN Sentinel Kill-Switch is active — outbound indexer test blocked to prevent clearnet leak"
            );
        }
        let proxy = self.settings.read().socks5_proxy_url.clone();
        let bound = self.bound_interface.read().clone();
        probe_torznab_indexer(indexer, bound.as_deref(), proxy.as_deref()).await
    }

    pub async fn browse_trending(
        &self,
        category: SearchCategory,
        limit: Option<usize>,
    ) -> Result<SearchResponse> {
        if *self.shield_status.read() == ShieldStatus::HaltedBlocked {
            bail!(
                "VPN Sentinel Kill-Switch is active — outbound search blocked to prevent clearnet leak"
            );
        }
        let started = Instant::now();
        let proxy = self.settings.read().socks5_proxy_url.clone();
        let bound = self.bound_interface.read().clone();
        let client = self
            .search_pool
            .client_for(bound.as_deref(), proxy.as_deref(), 8)?;
        let cap = limit.unwrap_or(80).clamp(10, 100);
        let items = query_apibay_trending(&client, category, cap).await?;
        let total_raw = items.len();
        let ranked = deduplicate_and_rank_results(items, "seeders", 0);
        Ok(SearchResponse {
            query: String::new(),
            category,
            total_raw_hits: total_raw,
            elapsed_ms: started.elapsed().as_millis() as u64,
            cached: false,
            provider_stats: vec![crate::search::ProviderSearchStat {
                provider_id: "apibay".to_string(),
                provider_name: "ApiBay Top 100".to_string(),
                ok: true,
                result_count: ranked.len(),
                elapsed_ms: started.elapsed().as_millis() as u64,
                error: None,
            }],
            items: ranked,
            deep: false,
            query_variants: Vec::new(),
        })
    }

    pub async fn search_structured(&self, req: SearchQueryRequest) -> Result<SearchResponse> {
        if *self.shield_status.read() == ShieldStatus::HaltedBlocked {
            bail!(
                "VPN Sentinel Kill-Switch is active — outbound search blocked to prevent clearnet leak"
            );
        }

        let (builtin, torznab, yamls, proxy) = {
            let s = self.settings.read();
            let bp = reconcile_builtin_providers(&s.builtin_providers);
            (
                bp,
                s.torznab_indexers.clone(),
                s.cardigann_yamls.clone(),
                s.socks5_proxy_url.clone(),
            )
        };
        let bound = self.bound_interface.read().clone();

        let cache_key = self.compute_search_cache_key(
            &req,
            &builtin,
            &torznab,
            &yamls,
            bound.as_deref(),
            proxy.as_deref(),
        );

        let sort_by = req.sort_by.as_deref().unwrap_or("relevance");
        let min_seeders = req.min_seeders.unwrap_or(0);

        if let Some((ts, cached_resp)) = self.search_cache.read().get(&cache_key).cloned() {
            if ts.elapsed() < Duration::from_secs(60) {
                let mut resp = cached_resp;
                resp.cached = true;
                resp.items = filter_and_sort_cached_items(&resp.items, sort_by, min_seeders);
                return Ok(resp);
            }
        }

        // Singleflight: coalesce concurrent identical queries instead of hammering upstream twice.
        let (is_leader, mut rx_or_tx) = {
            let mut inflight = self.search_inflight.lock().await;
            if let Some(tx) = inflight.get(&cache_key) {
                (false, Err(tx.subscribe()))
            } else {
                let (tx, _rx) = tokio::sync::watch::channel(None);
                let tx = Arc::new(tx);
                inflight.insert(cache_key.clone(), tx.clone());
                (true, Ok(tx))
            }
        };

        if !is_leader {
            if let Err(ref mut rx) = rx_or_tx {
                while rx.borrow().is_none() {
                    if rx.changed().await.is_err() {
                        break;
                    }
                }
                if let Some(mut resp) = rx.borrow().clone() {
                    resp.cached = true;
                    resp.items = filter_and_sort_cached_items(&resp.items, sort_by, min_seeders);
                    return Ok(resp);
                }
            }
        }

        // Query un-filtered by min_seeders so the 60s cache serves instant filter adjustments
        let mut raw_req = req.clone();
        raw_req.min_seeders = Some(0);
        let mut fresh = search_all_sources_with_pool(
            &self.search_pool,
            &builtin,
            &torznab,
            &yamls,
            &raw_req,
            bound,
            proxy,
        )
        .await;

        if !fresh.items.is_empty() {
            let mut cache = self.search_cache.write();
            if cache.len() >= 64 {
                if let Some(oldest_key) = cache
                    .iter()
                    .min_by_key(|(_, (ts, _))| *ts)
                    .map(|(k, _)| k.clone())
                {
                    cache.remove(&oldest_key);
                }
            }
            cache.insert(cache_key.clone(), (Instant::now(), fresh.clone()));
        }

        if let Ok(tx) = rx_or_tx {
            let _ = tx.send(Some(fresh.clone()));
        }
        self.search_inflight.lock().await.remove(&cache_key);

        if min_seeders > 0 || sort_by != "relevance" {
            fresh.items = filter_and_sort_cached_items(&fresh.items, sort_by, min_seeders);
        }
        Ok(fresh)
    }

    pub async fn search_stream<F>(&self, req: SearchQueryRequest, mut emit: F) -> Result<()>
    where
        F: FnMut(SearchStreamEvent),
    {
        if *self.shield_status.read() == ShieldStatus::HaltedBlocked {
            bail!(
                "VPN Sentinel Kill-Switch is active — outbound search blocked to prevent clearnet leak"
            );
        }

        let (builtin, torznab, yamls, proxy) = {
            let s = self.settings.read();
            let bp = reconcile_builtin_providers(&s.builtin_providers);
            (
                bp,
                s.torznab_indexers.clone(),
                s.cardigann_yamls.clone(),
                s.socks5_proxy_url.clone(),
            )
        };
        let bound = self.bound_interface.read().clone();
        let cache_key = self.compute_search_cache_key(
            &req,
            &builtin,
            &torznab,
            &yamls,
            bound.as_deref(),
            proxy.as_deref(),
        );
        let sort_by = req.sort_by.as_deref().unwrap_or("relevance");
        let min_seeders = req.min_seeders.unwrap_or(0);

        if let Some((ts, cached_resp)) = self.search_cache.read().get(&cache_key).cloned() {
            if ts.elapsed() < Duration::from_secs(60) {
                let mut resp = cached_resp;
                resp.cached = true;
                resp.items = filter_and_sort_cached_items(&resp.items, sort_by, min_seeders);
                emit(SearchStreamEvent::Done { response: resp });
                return Ok(());
            }
        }

        let mut raw_req = req.clone();
        raw_req.min_seeders = Some(0);
        let fresh = search_all_sources_stream(
            &self.search_pool,
            &builtin,
            &torznab,
            &yamls,
            &raw_req,
            bound,
            proxy,
            &mut emit,
        )
        .await;

        if !fresh.items.is_empty() {
            let mut cache = self.search_cache.write();
            if cache.len() >= 64 {
                if let Some(oldest_key) = cache
                    .iter()
                    .min_by_key(|(_, (ts, _))| *ts)
                    .map(|(k, _)| k.clone())
                {
                    cache.remove(&oldest_key);
                }
            }
            cache.insert(cache_key, (Instant::now(), fresh));
        }

        Ok(())
    }

    pub async fn search(&self, query: &str) -> Vec<SearchResultItem> {
        self.search_structured(SearchQueryRequest {
            query: query.to_string(),
            ..Default::default()
        })
        .await
        .map(|r| r.items)
        .unwrap_or_default()
    }

    /// Reconciles active kernel network interfaces against `VpnMode`:
    /// - Immediately halts active peer sockets on VPN drop (<500ms zero-leak guarantee).
    /// - Hot-rebinds `IP_BOUND_IF` / `IPV6_BOUND_IF` when WireGuard/ProtonVPN shifts `utun` index.
    pub async fn reconcile_vpn_and_session(&self, force_rebind: bool) {
        let settings = self.settings();
        match resolve_active_vpn_interface(&settings.vpn_mode).await {
            Ok(Some(iface)) => {
                let prev_if = self.bound_interface.read().clone();
                let dns = inspect_macos_dns(Some(&iface.name)).await;
                *self.dns_warning.write() = dns.warning.clone();

                if force_rebind || prev_if.as_deref() != Some(iface.name.as_str()) {
                    info!(
                        old = ?prev_if,
                        new = %iface.name,
                        index = iface.index,
                        "VPN Sentinel binding session to tunnel interface"
                    );
                    *self.shield_status.write() = ShieldStatus::RebindingOrWarning;
                    let cfg = Self::make_engine_config(
                        &settings,
                        &self.app_data_dir,
                        Some(iface.name.clone()),
                    );
                    match self.engine.rebind_session(cfg).await {
                        Ok(()) => {
                            *self.bound_interface.write() = Some(iface.name);
                            self.search_pool.clear_clients();
                            *self.shield_status.write() = if dns.tahoe_ranking_leak_detected {
                                ShieldStatus::RebindingOrWarning
                            } else {
                                ShieldStatus::LockedVerified
                            };
                        }
                        Err(e) => {
                            warn!("Failed to rebind session onto VPN tunnel: {e:#}");
                            self.engine.halt_network_immediately().await;
                            *self.bound_interface.write() = None;
                            *self.shield_status.write() = ShieldStatus::HaltedBlocked;
                        }
                    }
                } else {
                    *self.shield_status.write() = if dns.tahoe_ranking_leak_detected {
                        ShieldStatus::RebindingOrWarning
                    } else {
                        ShieldStatus::LockedVerified
                    };
                }
            }
            Ok(None) => {
                // VpnMode::Off
                let prev_if = self.bound_interface.read().clone();
                *self.dns_warning.write() = None;
                *self.shield_status.write() = ShieldStatus::Unlocked;
                if force_rebind || prev_if.is_some() {
                    let cfg = Self::make_engine_config(&settings, &self.app_data_dir, None);
                    if let Err(e) = self.engine.rebind_session(cfg).await {
                        warn!("Session rebind (unlocked) failed: {e:#}");
                    }
                    *self.bound_interface.write() = None;
                    self.search_pool.clear_clients();
                }
            }
            Err(e) => {
                // Fail-Closed Kill Switch!
                if *self.shield_status.read() != ShieldStatus::HaltedBlocked {
                    warn!("VPN Sentinel Fail-Closed triggered: {e}");
                }
                self.engine.halt_network_immediately().await;
                *self.bound_interface.write() = None;
                *self.shield_status.write() = ShieldStatus::HaltedBlocked;
            }
        }
    }

    fn spawn_vpn_sentinel_loop(daemon: Arc<Self>) {
        let mut rx = spawn_network_and_wake_monitors();
        tokio::spawn(async move {
            while let Some(ev) = rx.recv().await {
                match ev {
                    SentinelEvent::NetworkChanged => {
                        daemon.reconcile_vpn_and_session(false).await;
                    }
                    SentinelEvent::SystemDidWake { retry_delay_secs } => {
                        info!(
                            retry_delay_secs,
                            "Running post-wake VPN tunnel & Tahoe DNS verification"
                        );
                        daemon.reconcile_vpn_and_session(false).await;
                    }
                }
            }
        });
    }

    fn spawn_housekeeping_loop(daemon: Arc<Self>) {
        tokio::spawn(async move {
            let mut tick_count: u64 = 0;
            let mut interval = tokio::time::interval(Duration::from_secs(1));
            loop {
                interval.tick().await;
                tick_count += 1;

                // 1. Update 1 Hz speed sparklines (60-second rolling window)
                let torrents = daemon.engine.list_torrents().await;
                let down_sum: u64 = torrents.iter().map(|t| t.download_speed_bps).sum();
                let up_sum: u64 = torrents.iter().map(|t| t.upload_speed_bps).sum();
                let has_active_dl = torrents
                    .iter()
                    .any(|t| t.state == "downloading" || t.state == "checking");

                {
                    let mut ds = daemon.down_sparkline.write();
                    if ds.len() >= 60 {
                        ds.pop_front();
                    }
                    ds.push_back(down_sum);

                    let mut us = daemon.up_sparkline.write();
                    if us.len() >= 60 {
                        us.pop_front();
                    }
                    us.push_back(up_sum);
                }

                // 2. Stamp com.apple.quarantine strictly on newly completed torrent files + fire post-download hook
                let newly_finished = daemon.engine.drain_newly_finished_for_quarantine();
                if !newly_finished.is_empty() {
                    let hook = daemon.settings.read().post_download_hook.clone();
                    for item in newly_finished {
                        let paths = item.file_paths.clone();
                        tokio::task::spawn_blocking(move || {
                            let _ = stamp_quarantine_paths(&paths);
                        });
                        if let Some(ref script) = hook {
                            let sc = script.clone();
                            tokio::spawn(async move {
                                run_post_download_hook(
                                    &sc,
                                    &item.name,
                                    &item.info_hash,
                                    &item.output_folder,
                                )
                                .await;
                            });
                        }
                    }
                }

                // 2b. Enforce seeding completion / ratio cut-off policy (cuts peer connections on finish)
                daemon.enforce_seeding_policy_with(&torrents).await;

                // 3. Every 15 seconds: Power/Thermal/Disk Guard + Alt-Speed Schedule + Watch Folder
                if tick_count % 15 == 1 {
                    let settings = daemon.settings();
                    let pd = evaluate_guards(
                        &daemon.power_mgr,
                        &settings.power_disk,
                        &PathBuf::from(&settings.download_dir),
                        has_active_dl,
                    )
                    .await;

                    if pd.low_disk_paused && !daemon.low_disk_auto_paused.swap(true, Ordering::Relaxed) {
                        let _ = daemon.engine.pause_all().await;
                    } else if !pd.low_disk_paused {
                        daemon.low_disk_auto_paused.store(false, Ordering::Relaxed);
                    }
                    *daemon.last_power_disk.write() = pd;

                    daemon.apply_effective_rate_limits().await;

                    if let Some(ref wf) = settings.watch_folder {
                        let wf_path = PathBuf::from(wf);
                        for (_path, bytes) in scan_watch_folder(&wf_path) {
                            let req = if bytes.starts_with(b"magnet:") {
                                AddRequest {
                                    source_url_or_magnet: Some(
                                        String::from_utf8_lossy(&bytes).trim().to_string(),
                                    ),
                                    ..Default::default()
                                }
                            } else {
                                AddRequest {
                                    torrent_bytes_b64: Some(
                                        base64::engine::general_purpose::STANDARD.encode(bytes),
                                    ),
                                    ..Default::default()
                                }
                            };
                            let _ = daemon.engine.add_torrent(req).await;
                        }
                    }
                }

                // 4. Every 120 seconds: RSS Auto-Downloader Regex Rules
                if tick_count % 120 == 5 {
                    let rules = daemon.settings.read().rss_rules.clone();
                    let bound = daemon.bound_interface.read().clone();
                    for rule in rules.into_iter().filter(|r| r.enabled) {
                        let mut seen = daemon.rss_seen.read().clone();
                        if let Ok(grabs) = evaluate_rss_rule(&rule, &mut seen, bound.as_deref()).await {
                            *daemon.rss_seen.write() = seen;
                            for g in grabs {
                                info!(rule = %g.rule_name, title = %g.title, "RSS Auto-Downloader matched torrent");
                                let _ = daemon
                                    .engine
                                    .add_torrent(AddRequest {
                                        source_url_or_magnet: Some(g.download_url),
                                        save_path: g.save_path,
                                        category: g.category,
                                        ..Default::default()
                                    })
                                    .await;
                            }
                        }
                    }
                }
            }
        });
    }

    /// Builds a compact viewport-scoped telemetry snapshot for the 4 Hz `tauri::ipc::Channel`.
    pub async fn build_telemetry_snapshot(
        &self,
        viewport_range: Option<(usize, usize)>,
    ) -> TelemetrySnapshot {
        let all = self.engine.list_torrents().await;
        let total_torrents = all.len();
        let (active_downloads, seeding_count, completed_count, paused_count) =
            count_transfer_buckets(&all);
        let mut global_download_bps = 0u64;
        let mut global_upload_bps = 0u64;

        for t in &all {
            global_download_bps += t.download_speed_bps;
            global_upload_bps += t.upload_speed_bps;
        }

        let (viewport_start, sliced) = if let Some((start, end)) = viewport_range {
            let s = start.min(all.len());
            let e = end.min(all.len()).max(s);
            (s, all[s..e].to_vec())
        } else {
            (0, all)
        };

        let alt_speed_engaged = {
            let s = self.settings.read();
            s.alt_speed_manual_active || s.alt_speed_schedule.should_engage_now()
        };

        TelemetrySnapshot {
            total_torrents,
            active_downloads,
            seeding_count,
            completed_count,
            paused_count,
            global_download_bps,
            global_upload_bps,
            down_sparkline: self.down_sparkline.read().iter().copied().collect(),
            up_sparkline: self.up_sparkline.read().iter().copied().collect(),
            alt_speed_engaged,
            shield_status: *self.shield_status.read(),
            bound_vpn_interface: self.bound_interface.read().clone(),
            dns_warning: self.dns_warning.read().clone(),
            power_disk: self.last_power_disk.read().clone(),
            localhost_http_port: self.http_port(),
            viewport_start,
            torrents: sliced,
        }
    }

    /// Auto-pauses completed seeding torrents according to `stop_seeding_on_complete`
    /// or `max_seed_ratio_enabled` / `max_seed_ratio`, cutting peer connections immediately.
    /// Tracks already auto-paused hashes so an explicit user Resume is never overridden.
    pub async fn enforce_seeding_policy_with(&self, torrents: &[TorrentSummary]) {
        let settings = self.settings();
        let to_pause: Vec<String> = {
            let mut guard = self.auto_paused_seeding.write();
            let finished_hashes: HashSet<&str> = torrents
                .iter()
                .filter(|t| t.finished && t.state != "downloading" && t.state != "checking")
                .map(|t| t.info_hash.as_str())
                .collect();
            guard.retain(|h| finished_hashes.contains(h.as_str()));

            torrents
                .iter()
                .filter(|t| should_auto_pause_seeding(t, &settings, &guard))
                .map(|t| t.info_hash.clone())
                .collect()
        };

        for hash in to_pause {
            match self.engine.pause(&hash).await {
                Ok(()) => {
                    info!(
                        info_hash = %hash,
                        stop_on_complete = settings.stop_seeding_on_complete,
                        "Auto-paused completed torrent and severed peer connections"
                    );
                    self.auto_paused_seeding.write().insert(hash);
                }
                Err(e) => {
                    warn!(info_hash = %hash, "Failed to auto-pause completed torrent: {e:#}");
                }
            }
        }
    }
}

pub(crate) fn count_transfer_buckets(torrents: &[TorrentSummary]) -> (usize, usize, usize, usize) {
    let mut active_downloads = 0usize;
    let mut seeding_count = 0usize;
    let mut completed_count = 0usize;
    let mut paused_count = 0usize;

    for t in torrents {
        match t.state.as_str() {
            "downloading" | "checking" => active_downloads += 1,
            "seeding" => seeding_count += 1,
            "paused" if t.finished => completed_count += 1,
            "paused" => paused_count += 1,
            _ => {}
        }
    }

    (active_downloads, seeding_count, completed_count, paused_count)
}

pub(crate) fn should_auto_pause_seeding(
    t: &TorrentSummary,
    settings: &AppSettings,
    already_auto_paused: &HashSet<String>,
) -> bool {
    if !t.finished || t.state != "seeding" || t.total_bytes == 0 {
        return false;
    }
    if already_auto_paused.contains(&t.info_hash) {
        return false;
    }
    if settings.stop_seeding_on_complete {
        return true;
    }
    if settings.max_seed_ratio_enabled && settings.max_seed_ratio >= 0.0 {
        return t.ratio >= settings.max_seed_ratio;
    }
    false
}

pub(crate) fn build_search_cache_key(
    req: &SearchQueryRequest,
    builtin: &[BuiltinProviderConfig],
    torznab: &[TorznabIndexerConfig],
    yamls: &[String],
    bound: Option<&str>,
    proxy: Option<&str>,
) -> String {
    let mut hasher = sha1_smol::Sha1::new();
    for p in builtin.iter().filter(|p| p.enabled) {
        hasher.update(b"B:");
        hasher.update(p.id.as_bytes());
    }
    for idx in torznab.iter().filter(|i| i.enabled) {
        hasher.update(b"T:");
        hasher.update(idx.id.as_bytes());
        hasher.update(idx.base_url.as_bytes());
        hasher.update(idx.proxy_url.as_deref().unwrap_or_default().as_bytes());
        for c in &idx.categories {
            hasher.update(&c.to_le_bytes());
        }
    }
    for y in yamls {
        hasher.update(b"Y:");
        hasher.update(y.as_bytes());
    }
    hasher.update(b"N:");
    hasher.update(bound.unwrap_or_default().as_bytes());
    hasher.update(b"|");
    hasher.update(proxy.unwrap_or_default().as_bytes());
    let fp = hasher.digest().to_string();
    format!(
        "{}::{:?}::deep={}::lim={:?}::{}",
        req.query.trim().to_ascii_lowercase(),
        req.category,
        req.deep,
        req.limit_per_provider,
        fp
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::{SearchCategory, SearchQueryRequest};

    #[test]
    fn test_search_cache_key_changes_when_torznab_url_or_yaml_changes() {
        let req = SearchQueryRequest {
            query: "ubuntu".to_string(),
            category: SearchCategory::Software,
            ..Default::default()
        };
        let bp = default_builtin_providers();
        let t1 = vec![TorznabIndexerConfig {
            id: "1".to_string(),
            name: "Prowlarr".to_string(),
            base_url: "http://127.0.0.1:9696/1/api".to_string(),
            api_key: "k1".to_string(),
            enabled: true,
            proxy_url: None,
            categories: vec![],
        }];
        let t2 = vec![TorznabIndexerConfig {
            id: "1".to_string(),
            name: "Prowlarr".to_string(),
            base_url: "http://127.0.0.1:9696/2/api".to_string(),
            api_key: "k1".to_string(),
            enabled: true,
            proxy_url: None,
            categories: vec![],
        }];
        let k1 = build_search_cache_key(&req, &bp, &t1, &["id: a".to_string()], None, None);
        let k2 = build_search_cache_key(&req, &bp, &t2, &["id: a".to_string()], None, None);
        let k3 = build_search_cache_key(&req, &bp, &t1, &["id: b".to_string()], None, None);
        assert_ne!(k1, k2);
        assert_ne!(k1, k3);
    }

    #[test]
    fn test_legacy_settings_json_upgrades_with_all_fifteen_builtin_providers() {
        let mut val = serde_json::to_value(AppSettings::default_for_home()).unwrap();
        if let Some(obj) = val.as_object_mut() {
            obj.remove("builtin_providers");
            obj.remove("stop_seeding_on_complete");
            obj.remove("max_seed_ratio_enabled");
            obj.remove("max_seed_ratio");
        }
        let legacy_json = serde_json::to_string(&val).unwrap();
        let upgraded: AppSettings = serde_json::from_str(&legacy_json).unwrap();
        assert_eq!(upgraded.builtin_providers.len(), 15);
        assert!(upgraded.builtin_providers.iter().all(|p| p.enabled));
        assert!(upgraded.stop_seeding_on_complete);
        assert!(!upgraded.max_seed_ratio_enabled);
        assert!((upgraded.max_seed_ratio - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn test_should_auto_pause_seeding_cuts_on_complete_and_respects_manual_resume() {
        let settings = AppSettings::default_for_home();
        let mut already = HashSet::new();

        let mut summary = TorrentSummary {
            id: 1,
            info_hash: "abc123".to_string(),
            name: "Sample.mkv".to_string(),
            state: "downloading".to_string(),
            is_private: false,
            is_sequential: false,
            progress_bytes: 500,
            total_bytes: 1000,
            uploaded_bytes: 100,
            progress_pct: 50.0,
            ratio: 0.2,
            download_speed_bps: 1024,
            upload_speed_bps: 256,
            eta_secs: Some(5),
            peers_live: 4,
            peers_connecting: 0,
            peers_seen: 10,
            output_folder: "/tmp".to_string(),
            finished: false,
            error: None,
            category: None,
            watch_and_purge: false,
            added_at_unix: 0,
        };

        // Never cut connections while still downloading.
        assert!(!should_auto_pause_seeding(&summary, &settings, &already));

        // Once 100% downloaded and seeding, cut connections immediately.
        summary.state = "seeding".to_string();
        summary.finished = true;
        summary.progress_bytes = 1000;
        summary.progress_pct = 100.0;
        assert!(should_auto_pause_seeding(&summary, &settings, &already));

        // If the user explicitly resumes after we auto-paused once, do not re-pause.
        already.insert("abc123".to_string());
        assert!(!should_auto_pause_seeding(&summary, &settings, &already));
    }

    #[test]
    fn test_should_auto_pause_seeding_ratio_limit_when_continuous_seeding_enabled() {
        let mut settings = AppSettings::default_for_home();
        settings.stop_seeding_on_complete = false;
        settings.max_seed_ratio_enabled = true;
        settings.max_seed_ratio = 1.5;
        let already = HashSet::new();

        let mut summary = TorrentSummary {
            id: 2,
            info_hash: "def456".to_string(),
            name: "Linux.iso".to_string(),
            state: "seeding".to_string(),
            is_private: false,
            is_sequential: false,
            progress_bytes: 1000,
            total_bytes: 1000,
            uploaded_bytes: 1000,
            progress_pct: 100.0,
            ratio: 1.0,
            download_speed_bps: 0,
            upload_speed_bps: 4096,
            eta_secs: Some(0),
            peers_live: 2,
            peers_connecting: 0,
            peers_seen: 20,
            output_folder: "/tmp".to_string(),
            finished: true,
            error: None,
            category: None,
            watch_and_purge: false,
            added_at_unix: 0,
        };

        assert!(!should_auto_pause_seeding(&summary, &settings, &already));
        summary.ratio = 1.5;
        assert!(should_auto_pause_seeding(&summary, &settings, &already));
    }

    #[tokio::test]
    async fn test_daemon_search_structured_fails_closed_when_vpn_killswitch_halted() {
        let tmp_dir = std::env::temp_dir().join(format!("slp-search-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let mut init_cfg = AppSettings::default_for_home();
        init_cfg.listen_port = 0;
        init_cfg.localhost_http_port = 0;
        init_cfg.enable_dht = false;
        init_cfg.enable_lsd = false;
        init_cfg.enable_upnp = false;
        init_cfg.download_dir = tmp_dir.join("dl").to_string_lossy().into_owned();
        std::fs::write(
            tmp_dir.join("settings.json"),
            serde_json::to_string_pretty(&init_cfg).unwrap(),
        )
        .unwrap();

        let daemon = SlipstreamDaemon::boot(Some(tmp_dir.clone())).await.unwrap();
        let mut cfg = daemon.settings();
        cfg.vpn_mode = VpnMode::Manual {
            interface: "utun99".to_string(),
        };
        daemon.update_settings(cfg).await.unwrap();
        assert_eq!(daemon.shield_status(), ShieldStatus::HaltedBlocked);

        let err = daemon
            .search_structured(SearchQueryRequest {
                query: "ubuntu".to_string(),
                category: SearchCategory::Software,
                ..Default::default()
            })
            .await
            .expect_err("search_structured must fail closed when VPN Sentinel is HaltedBlocked");
        assert!(err.to_string().contains("Kill-Switch"));

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn test_count_transfer_buckets_separates_completed_from_paused() {
        let make = |state: &str, finished: bool| TorrentSummary {
            id: 1,
            info_hash: "0".repeat(40),
            name: "test".to_string(),
            state: state.to_string(),
            is_private: false,
            is_sequential: false,
            progress_bytes: if finished { 100 } else { 50 },
            total_bytes: 100,
            uploaded_bytes: 0,
            progress_pct: if finished { 100.0 } else { 50.0 },
            ratio: 0.0,
            download_speed_bps: 0,
            upload_speed_bps: 0,
            eta_secs: None,
            peers_live: 0,
            peers_connecting: 0,
            peers_seen: 0,
            output_folder: "/tmp".to_string(),
            finished,
            error: None,
            category: None,
            watch_and_purge: false,
            added_at_unix: 0,
        };

        let items = vec![
            make("downloading", false),
            make("checking", false),
            make("seeding", true),
            make("paused", true),  // completed transfer -> must NOT count as paused
            make("paused", false), // unfinished paused transfer
        ];
        assert_eq!(count_transfer_buckets(&items), (2, 1, 1, 1));
    }
}
