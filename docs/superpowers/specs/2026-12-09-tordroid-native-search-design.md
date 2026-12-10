# TorrDroid-Style Built-In Meta-Search & 1-Click Download Cockpit — Design Specification

**Date:** 2026-12-09  
**Target Project:** Slipstream (`slipstream-core`, `src-tauri`, `src/App.svelte`)  
**Status:** Approved

---

## 1. Problem & Goal

Slipstream previously shipped with empty `torznab_indexers` and `cardigann_yamls`, yielding zero search results until a user manually configured an external Prowlarr/Jackett server or Cardigann YAML schema, and required opening an Intake Modal (`Inspect & Download`) that switched away from the search view on every download.

**Goal:** Deliver a zero-setup, fast, free, TorrDroid-inspired search and instant download experience directly inside Slipstream:
1. **6 Built-In Free, Keyless, Sub-350ms Search Engines Enabled Out-of-the-Box:**
   - `knaben` (`POST https://api.knaben.org/v1` — meta-index aggregating 15+ public trackers including 1337x, RuTracker, TPB, RARBG archive, EZTV, TorrentGalaxy, LimeTorrents, Nyaa)
   - `bitsearch` (`GET https://bitsearch.eu/api/v1/search` — native JSON v1 crawler index with `verified` flag)
   - `torrents_csv` (`GET https://torrents-csv.com/service/search` — open-source DHT & scraped swarm index)
   - `apibay` (`GET https://apibay.org/q.php` — fast general catalog with `vip`/`trusted` uploader flags)
   - `nyaa` (`GET https://nyaa.si/?page=rss` — Anime & East Asian software/media RSS index with `<nyaa:infoHash>` and `<nyaa:trusted>`)
   - `archive_org` (`GET https://archive.org/advancedsearch.php` — public-domain & open-culture BitTorrent catalog)
2. **Preserve Full Extensibility & VPN Privacy:**
   - Run user-configured `Torznab` (Prowlarr/Jackett) and `Cardigann YAML` definitions concurrently alongside built-in engines.
   - Route all outbound HTTP requests through `build_bound_http_client` so active `IP_BOUND_IF` VPN bindings and SOCKS5 proxies are strictly honored, while allowing unlocked searches when `VpnMode::Off` is selected.
   - Immediately fail closed (zero clearnet leakage) if `ShieldStatus::HaltedBlocked` is active.
3. **TorrDroid 1-Click UX + Inline Live Progress + Auto-Grab Best Match:**
   - **1-Click Instant Download (`↓ Download`)**: Queues magnet/torrent immediately in the background without leaving the Search view; row action morphs into a live progress indicator (`↓ 42.1% • 18.4 MB/s`, `▶ Stream`, `Pause`/`Finder`) linked by lowercase BTIH `info_hash` to the 4 Hz `telemetry.torrents` feed.
   - **⚡ Auto-Grab Best Match Toggle**: TorrDroid signature toggle that automatically queues the #1 healthy, non-suspicious match (`seeders >= min_seeders` and `!suspicious`) when a search finishes.
   - **Secondary Actions**: `▶ Stream` (sequential HTTP 206 playback into IINA/VLC) and `Inspect` (opens Malware File-Tree Shield pre-flight modal for selective file picking).
   - **Global Quick-Search (`⌘F` & Toolbar Trigger)**: Jump directly to Search from anywhere, plus persistent local recent-search chips.

---

## 2. Backend Architecture (`crates/slipstream-core` & `src-tauri`)

### 2.1 Data Structures (`crates/slipstream-core/src/search.rs`)

- `SearchCategory`: `All`, `Video`, `Audio`, `Software`, `Games`, `Anime`, `Books`.
- `BuiltinProviderConfig`: `{ id: String, name: String, enabled: bool }`. Default helper `default_builtin_providers()` enables all 6 engines (`knaben`, `bitsearch`, `torrents_csv`, `apibay`, `nyaa`, `archive_org`) and is wired via `#[serde(default = "default_builtin_providers")]` on `AppSettings::builtin_providers` for seamless backward compatibility with existing `settings.json` files.
- `SearchQueryRequest`:
  - `query: String`
  - `category: SearchCategory` (defaults to `SearchCategory::All`)
  - `sort_by: Option<String>` (`"seeders"` | `"health"` | `"size_desc"` | `"size_asc"` | `"newest"`)
  - `min_seeders: Option<u32>`
  - `limit_per_provider: Option<usize>` (defaults to `45`, clamped `10..=100`)
- Enriched `SearchResultItem`:
  - Existing fields preserved (`indexer_id`, `indexer_name`, `title`, `download_url`, `magnet_url`, `info_hash`, `size_bytes`, `seeders`, `leechers`, `publish_date`, `category`, `details_url`) for backward compatibility with CLI / existing callers.
  - Added fields (with `#[serde(default)]`):
    - `sources: Vec<String>` — all corroborating engines/trackers that returned this `info_hash` (e.g., `["Knaben • 1337x", "Bitsearch", "Torrents-CSV"]`).
    - `verified: bool` — `true` when corroborated by `vip`/`trusted` (`apibay`), `verified` (`bitsearch`), `<nyaa:trusted>Yes</nyaa:trusted>`, `archive_org`, or `>= 2` independent providers.
    - `suspicious: bool` — `true` when Knaben `virusDetection >= 0.70` or title matches obvious executable spoof patterns (e.g. `.mkv.exe`, `.mp4.scr`, `.dmg.exe`).
    - `health_score: u8` — `0..=100` composite swarm score computed from log-scaled seeders, seed/leech ratio, multi-source corroboration, and verified status (penalized to `0` if `suspicious`).
    - `quality_tags: Vec<String>` — extracted media/archive badges (`"4K"`, `"1080p"`, `"720p"`, `"HDR"`, `"DV"`, `"x265"`, `"REMUX"`, `"FLAC"`, `"ARM64"`).
    - `created_unix: Option<i64>` — normalized Unix timestamp for accurate `"Newest"` sorting and relative age formatting (`"2d ago"`, `"3mo ago"`).
- `ProviderSearchStat`: `{ provider_id, provider_name, ok, result_count, elapsed_ms, error }`.
- `SearchResponse`: `{ query, category, total_raw_hits, elapsed_ms, cached, items, provider_stats }`.

### 2.2 Provider Adapters & Resilience

1. **Per-Provider Timeout & Error Isolation:** Each built-in provider runs in its own `tokio::spawn` task wrapped in `tokio::time::timeout(Duration::from_secs(6), ...)` using a VPN-bound `reqwest::Client`. Failures populate `ProviderSearchStat.error` without aborting sibling providers.
2. **Category Mapping:**
   - `knaben`: `categories` integer prefix list (`Video` → `[3000000, 5000000]`, `Audio` → `[1000000]`, `Software` → `[4000000]`, `Games` → `[2000000]`, `Anime` → `[6000000]`, `Books` → `[7000000]`).
   - `apibay`: `cat` query param (`Video` → `200`, `Audio` → `100`, `Software` → `300`, `Games` → `400`, `Books` → `601`, `All`/`Anime` → `0`). Ignores sentinel zero-hash (`0000000000000000000000000000000000000000`).
   - `bitsearch`: `category` query param where supported + post-filter fallback.
   - `nyaa`: `c` query param (`Anime` → `1_0`, `Audio` → `2_0`, `Books` → `3_0`, `Video` → `4_0`, `Software`/`Games` → `6_0`). Parses human-readable `<nyaa:size>` (`KiB`, `MiB`, `GiB`, `TiB`).
   - `torrents_csv`: queries `/service/search?q=<query>&size=<limit>`.
   - `archive_org`: queries `advancedsearch.php` constrained to `format:"Archive BitTorrent"` plus optional `mediatype:(movies|audio|software|texts)` filter.
3. **BTIH Normalization, Deduplication & Tracker Enrichment:**
   - Extracts 40-char lowercase hex BTIH either from `info_hash` field or `xt=urn:btih:<hash>` in `magnet_url`.
   - Deduplicates items sharing the same 40-char hex `info_hash`: merges `sources`, keeps `max(seeders)` and `max(leechers)`, unions `verified`, ORs `suspicious` (so any provider flagging malware wins), keeps richest `details_url` and `created_unix`, and builds an enriched magnet URI containing `dn=<urlencoded title>` plus 10 fast public UDP/HTTP trackers (`udp://tracker.opentrackr.org:1337/announce`, `udp://open.stealth.si:80/announce`, `udp://tracker.torrent.eu.org:451/announce`, `udp://open.demonii.com:1337/announce`, `udp://exodus.desync.com:6969/announce`, etc.) for rapid metadata resolution.
4. **60-Second In-Memory Query Cache (`SlipstreamDaemon`):**
   - `RwLock<HashMap<String, (Instant, SearchResponse)>>` keyed by `(normalized_query, category, enabled_providers_fingerprint)` with 60s TTL and max 32 entries to protect keyless rate limits (such as Bitsearch's 200 req/day/IP) on repeated searches.

### 2.3 Tauri & Daemon Integration

- `SlipstreamDaemon::search_structured(&self, req: SearchQueryRequest) -> Result<SearchResponse>`:
  - Checks `*self.shield_status.read() == ShieldStatus::HaltedBlocked`; if halted, returns `Err(anyhow!("VPN Kill-Switch is active — outbound search blocked to prevent clearnet leak"))`.
  - Checks 60s cache, otherwise executes `search_all_sources(...)`, caches non-empty responses, and applies requested sorting & `min_seeders` filtering.
- Keep `SlipstreamDaemon::search(&self, query: &str) -> Vec<SearchResultItem>` working via `search_structured` so existing callers/CLI remain 100% compatible.
- Add `#[tauri::command] async fn search_torrents(state: State<'_, AppState>, req: SearchQueryRequest) -> Result<SearchResponse, String>` in `src-tauri/src/lib.rs` (retaining `search_indexers` for backward compatibility).
- Update `SlipstreamDaemon::network_transparency_report()` to accurately list user-toggleable built-in public search APIs alongside Torznab/Cardigann.

---

## 3. Frontend UI/UX Specification (`src/App.svelte` & `src/lib/types.ts`)

1. **Navigation & Shortcuts:**
   - Sidebar entry updated to **`Search & Grab`** with pill **`6 Engines`** (reflecting active engine count).
   - Top toolbar includes a quick **`🔍 Search Torrents (⌘F)`** button; pressing `⌘F` focuses the Search view input immediately (unless already inside an input in another modal).
2. **TorrDroid Command Deck Header:**
   - Primary search bar with clear button, instant submit, and **`⚡ Auto-Grab Best`** toggle pill.
   - Category pills: `All`, `🎬 Video`, `🎵 Audio`, `💻 Apps & OS`, `🎮 Games`, `⛩️ Anime`, `📚 Books` (clicking re-runs or filters cleanly).
   - Recent search history chips (stored in `localStorage` under `slipstream.recent_searches`, max 8 items, 1-click run + individual/all clear).
   - Filter & Telemetry bar:
     - Instant text refine input (`Filter results…`), Quality filter chips (`All`, `4K`, `1080p`, `720p`, `HDR`, `x265`), Minimum Seeders (`Any`, `1+`, `5+`, `25+`), and Sort dropdown (`Most Seeders`, `Swarm Health`, `Largest`, `Smallest`, `Newest`).
     - Interactive **Engine Radar Strip**: clickable toggle pills for each of the 6 built-in providers (`Knaben`, `Bitsearch`, `Torrents-CSV`, `ApiBay`, `Nyaa`, `Archive.org`) showing live hit count & response latency (`184ms`) from `provider_stats`, persisted directly via `save_settings`.
3. **Result Row & Live Queue Sync (`O(1)` Info-Hash Map):**
   - Derived `torrentsByHash = Map<string, TorrentSummary>` from `telemetry.torrents` (lowercased `info_hash`).
   - Each search row displays:
     - **4-Bar Swarm Signal Meter** + `health_score` tooltip.
     - **Title + Quality Badges** (`4K`, `HDR`, `x265`) + **`✓ Verified`** badge or **`⚠️ Suspicious Payload`** warning pill.
     - **Metadata Line**: Size, Seeders (emerald), Leechers, Relative Age (`formatAge`), Category, and Multi-Source badges (`Knaben • 1337x` + `+2 more`).
     - **Action Zone**:
       - If `info_hash` is already in `torrentsByHash`: renders an **inline live transfer capsule** (`↓ 38.4% • 14.2 MB/s` or `SEEDING 100%` with mini progress track) + `▶ Stream` + `Pause/Resume` + `Queue ↗` button—no duplicate download!
       - Otherwise:
         - **`↓ Download`** (1-click instant background `add_torrent`, stays on Search view, shows brief `"Queued…"` spinner until 4 Hz telemetry picks up the hash; disabled in favor of `Inspect` if `item.suspicious` is true).
         - **`▶ Stream`** (queues sequentially in background and launches IINA/VLC via `stream_torrent`, keeping user in context).
         - **`Inspect`** (opens pre-flight Malware Shield file-tree modal).

---

## 4. Verification Plan

1. **Rust Unit Tests (`crates/slipstream-core/src/search.rs`):**
   - Parse fixtures for all 6 built-in providers (`knaben` JSON, `bitsearch` JSON, `torrents_csv` JSON, `apibay` JSON including zero-hash sentinel rejection, `nyaa` RSS XML including `GiB`/`MiB` size parser, `archive_org` JSON).
   - Verify BTIH cross-provider deduplication (merges `sources`, takes `max(seeders)`, preserves `suspicious` warning, injects trackers).
   - Verify quality tag extraction (`2160p`/`4K`, `HDR`, `x265`) and health score bounds (`0..=100`, `0` when suspicious).
   - Verify backward-compatible `AppSettings` deserialization when `builtin_providers` is omitted in JSON.
2. **Full Rust Workspace & E2E Tests:**
   - `cargo test -p slipstream-mse -p slipstream-net -p slipstream-core`
3. **Frontend Type & Production Bundle Verification:**
   - `npm run build` (Vite + Svelte 5 compilation check) and `cargo check --manifest-path src-tauri/Cargo.toml`.
