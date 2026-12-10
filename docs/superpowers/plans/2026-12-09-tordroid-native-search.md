# TorrDroid-Style Built-In Meta-Search & 1-Click Download Cockpit Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build a zero-setup, sub-350ms concurrent 6-engine torrent search backend in pure Rust (`Knaben`, `Bitsearch`, `Torrents-CSV`, `ApiBay`, `Nyaa`, `Internet Archive` + user `Torznab`/`Cardigann YAML`) paired with a TorrDroid-inspired Svelte 5 search cockpit supporting 1-click inline downloading, live queue progress morphing, and optional Auto-Grab Best Match.

**Architecture:** Fault-isolated async provider adapters in `crates/slipstream-core/src/search.rs` run concurrently under 6s timeouts over VPN-bound `reqwest` clients, feed a BTIH info-hash normalizer/deduplicator that merges multi-source corroboration, computes swarm health scores, and injects fast open UDP/HTTP trackers. `SlipstreamDaemon` enforces fail-closed VPN kill-switch checks and a 60s query cache, exposed via `search_torrents` Tauri IPC (and `slipstream-cli search`) to a redesigned Svelte 5 Search & Grab view.

**Tech Stack:** Rust 2021 (`tokio`, `reqwest` + `rustls`/`ring`, `quick-xml`, `serde`, `chrono`, `regex`), Tauri v2 IPC, TypeScript, Svelte 5 Runes (`$state`, `$derived`).

## Global Constraints

- Zero new Cargo or NPM dependencies (`Cargo.toml` and `package.json` already include every required crate/package).
- All 6 built-in search providers (`knaben`, `bitsearch`, `torrents_csv`, `apibay`, `nyaa`, `archive_org`) default to `enabled = true` via `#[serde(default = "default_builtin_providers")]` so existing `settings.json` files upgrade seamlessly.
- All outbound search requests route through `build_bound_http_client(bound_interface, proxy_url)`; when `ShieldStatus::HaltedBlocked` is active, searches fail closed immediately with zero clearnet traffic.
- Strict TDD for all backend parsing, normalization, deduplication, quality-tag extraction, health scoring, and daemon settings/VPN guard logic.

---

### Task 1: Pure-Rust 6-Provider Parsers, BTIH Deduplicator, Tracker Booster & Quality/Health Engine

**Files:**
- Modify: `crates/slipstream-core/src/search.rs`

**Interfaces:**
- Produces:
  - `SearchCategory`, `BuiltinProviderConfig`, `default_builtin_providers()`
  - `SearchQueryRequest`, `ProviderSearchStat`, `SearchResponse`
  - Enriched `SearchResultItem` (`sources`, `verified`, `suspicious`, `health_score`, `quality_tags`, `created_unix`)
  - Pure parser functions (`parse_knaben_json`, `parse_bitsearch_json`, `parse_torrents_csv_json`, `parse_apibay_json`, `parse_nyaa_rss`, `parse_archive_org_json`, `parse_human_size_bytes`, `deduplicate_and_rank_results`)
  - Async orchestrator `search_all_sources(...) -> SearchResponse` (plus backward-compatible `search_all_indexers(...) -> Vec<SearchResultItem>`)

- [ ] **Step 1: Write failing unit tests in `crates/slipstream-core/src/search.rs`** covering all 6 provider response fixtures (`knaben`, `bitsearch`, `torrents_csv`, `apibay` + zero-hash sentinel skip, `nyaa` RSS + `GiB`/`MiB` parser, `archive_org`), BTIH deduplication (`sources` merge, `max(seeders)`, `suspicious` flag propagation, tracker injection), and quality-tag/health-score calculation.
- [ ] **Step 2: Run `cargo test -p slipstream-core search::tests` and verify compilation/test failure (RED).**
- [ ] **Step 3: Implement the types, parsers, BTIH deduplicator, tracker injector, and `search_all_sources` concurrent fan-out in `crates/slipstream-core/src/search.rs`.**
- [ ] **Step 4: Run `cargo test -p slipstream-core search::tests` and verify all tests pass with zero warnings (GREEN).**

---

### Task 2: Daemon 60s Cache, Fail-Closed VPN Guard, Backward-Compatible Settings, CLI & Tauri Command

**Files:**
- Modify: `crates/slipstream-core/src/daemon.rs`
- Modify: `crates/slipstream-core/src/services.rs`
- Modify: `src-tauri/src/lib.rs`
- Modify: `src-tauri/src/bin/slipstream_cli.rs`

**Interfaces:**
- Consumes: `BuiltinProviderConfig`, `default_builtin_providers`, `SearchQueryRequest`, `SearchResponse`, `search_all_sources` from `slipstream_core::search`
- Produces:
  - `AppSettings::builtin_providers: Vec<BuiltinProviderConfig>` (`#[serde(default = "default_builtin_providers")]`)
  - `SlipstreamDaemon::search_structured(&self, req: SearchQueryRequest) -> Result<SearchResponse>`
  - `UnixSocketCommand::Search { query: String, category: Option<SearchCategory> }` + `slipstream-cli search <query>`
  - Tauri command `search_torrents(state: State<'_, AppState>, req: SearchQueryRequest) -> Result<SearchResponse, String>`

- [ ] **Step 1: Write failing unit tests in `crates/slipstream-core/src/daemon.rs`** verifying legacy `settings.json` (without `builtin_providers`) deserializes with all 6 default providers enabled, and `search_structured` fails closed when `ShieldStatus::HaltedBlocked` is set.
- [ ] **Step 2: Run `cargo test -p slipstream-core daemon` to verify RED.**
- [ ] **Step 3: Implement `AppSettings::builtin_providers`, 60s query cache, `SlipstreamDaemon::search_structured`, `UnixSocketCommand::Search`, `slipstream-cli search`, and Tauri `search_torrents` handler.**
- [ ] **Step 4: Run `cargo test -p slipstream-core` and `cargo check --manifest-path src-tauri/Cargo.toml` to verify GREEN.**

---

### Task 3: TorrDroid-Style Search & Grab Svelte 5 UI + Live Queue Morphing

**Files:**
- Modify: `src/lib/types.ts`
- Modify: `src/lib/format.ts`
- Modify: `src/App.svelte`

**Interfaces:**
- Consumes: `search_torrents` Tauri command (`SearchQueryRequest` → `SearchResponse`), `save_settings` (`AppSettings.builtin_providers`), `add_torrent`, `stream_torrent`, and 4 Hz `telemetry.torrents`.
- Produces:
  - `formatRelativeAge(createdUnix: number | null, fallbackDate: string | null): string` in `src/lib/format.ts`
  - TorrDroid Search & Grab Cockpit in `src/App.svelte`:
    - Global `⌘F` shortcut + Top Toolbar quick-search button + Sidebar `"Search & Grab"` with active engine count pill
    - Category pills (`All`, `Video`, `Audio`, `Apps & OS`, `Games`, `Anime`, `Books`), **`⚡ Auto-Grab Best`** toggle, and persistent recent search chips
    - Instant text refine, quality filter chips (`4K`, `1080p`, `720p`, `HDR`, `x265`), min-seeders selector, sort selector, and interactive **Engine Radar Strip** (live latency, hit counts, 1-click engine toggles)
    - High-density result rows with 4-bar Swarm Signal Meter, quality/verified/suspicious badges, multi-source chips, and **1-Click Instant Download (`↓ Download`)** that stays on Search and morphs into an inline live progress capsule synced with `telemetry.torrents` by `info_hash`

- [ ] **Step 1: Update TypeScript interfaces in `src/lib/types.ts` and add `formatRelativeAge` in `src/lib/format.ts`.**
- [ ] **Step 2: Implement the TorrDroid Search & Grab view, inline live queue morphing, `⚡ Auto-Grab Best` workflow, Engine Radar toggles, and Settings provider checkboxes in `src/App.svelte`.**
- [ ] **Step 3: Run `npm run build` and `cargo test -p slipstream-mse -p slipstream-net -p slipstream-core` + `cargo check --manifest-path src-tauri/Cargo.toml` to verify clean compilation and 0 errors.**
