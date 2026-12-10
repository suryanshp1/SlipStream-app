# AGENTS.md

Guidance for coding agents working in the **Slipstream** repository.

## 1. Project Overview

Slipstream is an Apple Silicon-first, Apache-2.0 open-source macOS BitTorrent client built with **Rust + Tauri v2 + Svelte 5**. It targets macOS 13.0+ (`aarch64-apple-darwin`) and combines native macOS ergonomics with:

- **Zero-Leak Smart VPN Sentinel** (`IP_BOUND_IF` / `IPV6_BOUND_IF`, `SCDynamicStore`, `NSWorkspaceDidWakeNotification`, macOS DNS leak detection).
- **Pure-Rust BitTorrent Core** (vendored `librqbit` behind an async `TorrentEngine` trait, extended with `slipstream-mse` RC4/DH encryption, Rarest-First piece picking, and strict BEP-27 enforcement).
- **Instant IINA / VLC Streaming** (localhost HTTP `206` byte-range server with 256-bit capability token, eager first/final 2% `moov`/Cues pre-fetch, and Watch & Purge scratch mode).
- **Zero-Python Search & `*arr` Integration** (pure-Rust Torznab client, BYO Cardigann YAML evaluator, RSS regex auto-downloader, and qBittorrent Web API v2 compatibility).
- **MacBook Hardware & Security Hygiene** (`IOPMAssertionCreateWithName` sleep guard with battery/thermal cutoffs, `statvfs` low-disk guard, `com.apple.quarantine` `xattr` stamping, and pre-download Malware File-Tree Shield).

---

## 2. Repository Structure

| Path | Responsibility |
| :--- | :--- |
| `src/` | Svelte 5 + TypeScript frontend (`App.svelte`, `app.css`, `components/`, `lib/`). |
| `src-tauri/` | Tauri v2 host (`src/lib.rs`), macOS Menu Bar tray, `WKWebView` lifecycle, and `slipstream-cli` (`src/bin/slipstream_cli.rs`). |
| `crates/slipstream-core/` | `TorrentEngine` trait, `SlipstreamDaemon`, HTTP 206 streamer, Torznab/Cardigann search, RSS, qBit v2 API, power/disk/malware guards. |
| `crates/slipstream-net/` | Smart VPN Sentinel (`IP_BOUND_IF` / `IPV6_BOUND_IF` socket binding, `utun` detection filtering `utun0`, DNS leak diagnostics). |
| `crates/slipstream-mse/` | Diffie-Hellman + RC4 MSE/PE protocol encryption (`Prefer` / `Require` / `Off`) with subgroup-confinement key validation. |
| `crates/librqbit/` | Vendored pure-Rust BitTorrent engine fork. |
| `raycast-extension/` | Official Raycast extension communicating over `ipc.sock`. |
| `apple-shortcuts/` | Shell runner (`slipstream-shortcut-runner.sh`) for Apple Shortcuts over `ipc.sock`. |
| `packaging/` | Homebrew Cask formula (`packaging/homebrew/slipstream.rb`). |
| `scripts/` | Release packaging (`scripts/build-dmg.sh` with Developer ID signing and `notarytool`). |
| `PRD.md` | Authoritative Product Requirements Document and CTO architecture specification. |

---

## 3. Build, Test & Packaging Commands

```bash
# Install frontend dependencies
npm install

# Run all Rust workspace tests (core, MSE/PE, VPN net, guards)
cargo test --workspace

# Run librqbit piece-tracker tests
cargo test -p librqbit piece_tracker

# Build frontend only (type-check/bundle via Vite)
npm run build

# Launch interactive Tauri v2 dev app
npm run tauri dev

# Build release .dmg (arm64 default; supports --sign and --notarize)
./scripts/build-dmg.sh
```

Always run `cargo test --workspace` and `npm run build` before considering any change complete.

---

## 4. Non-Negotiable Architectural Invariants

1. **Four-Path Communication Contract (`src-tauri/src/lib.rs`)**
   - **Control Plane (`#[tauri::command]`)**: Typed, low-frequency actions only (add magnet, pause/resume, settings, VPN profile). Never return raw `Vec<u8>` buffers or full-table dumps over `invoke`.
   - **Real-Time Telemetry Plane (`tauri::ipc::Channel`)**: 4 Hz (`250 ms`) viewport-scoped `TelemetrySnapshot` stream. Must halt serialization immediately when `WKWebView` closes (`0%` UI CPU).
   - **Binary Asset Plane (`slipstream-asset://`)**: Serve local thumbnails/binary assets off the JS thread.
   - **External Ecosystem Plane**: `127.0.0.1` `axum` HTTP 206 + qBit Web API v2, and `0600`-permissioned Unix domain socket (`~/Library/Application Support/com.slipstream.app/ipc.sock`) for `slipstream-cli`, Raycast, and Apple Shortcuts.

2. **True Zero-Footprint Background Mode**
   - Closing the main window must **destroy** `WKWebView` while keeping the Rust Tokio daemon and Menu Bar HUD alive (`RunEvent::ExitRequested { api.prevent_exit() }`).
   - Launching with `--headless` (or Login Items) must create **zero** `WKWebView` instances to avoid WebKit's hidden-window first-frame stall.

3. **Engine & Networking Discipline**
   - Keep protocol logic isolated behind `TorrentEngine` in `crates/slipstream-core/src/engine.rs`. Do not introduce C++ FFI (`libtorrent-rasterbar`).
   - All peer/tracker/search sockets must route through `slipstream-net` interface binding (`IP_BOUND_IF` / `IPV6_BOUND_IF`) when VPN Sentinel is active; never leak packets on `en0`.
   - Keep `reqwest` pinned to `rustls-no-provider` with `rustls::crypto::ring::default_provider()` (never mix `aws-lc-rs` on macOS ARM64 Tauri builds).

4. **Frontend Conventions (`src/`)**
   - Use **Svelte 5 runes** (`$state`, `$derived`, `$props`, `$effect`)—do not introduce legacy Svelte 4 `$:` reactive statements or stores.
   - Keep `TransferQueue.svelte` virtualized (`ROW_HEIGHT = 58`) so 2,000+ torrents scroll at 60 fps.
   - Follow the design tokens, layout geometry, and interaction rules in `DESIGN.md`.

5. **Security, Privacy & Legal Guardrails**
   - **Zero Telemetry**: Never add analytics, crash-reporting beacons, or undocumented outbound requests. Any new outbound capability must be reflected in `NetworkTransparencyReport`.
   - **Malware & Quarantine**: Preserve `com.apple.quarantine` `xattr` tagging and Malware File-Tree Shield checks for executable payloads (`.app`, `.pkg`, `.dmg`, `.command`, `.sh`, Mach-O).
   - **Grokster Safe Harbor**: Never bundle pre-configured piracy trackers, links, or site definitions. Search remains user-configured Torznab / BYO Cardigann YAML.
   - **Release & Signing**: Never commit `.p8`, `.p12`, or signing credentials. Release profile in `Cargo.toml` must keep `opt-level = "z"`, `lto = true`, `codegen-units = 1`, `strip = true`, `panic = "abort"`. Sign inside-out; never use `codesign --deep`.
