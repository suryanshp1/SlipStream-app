# Slipstream v1.0.0 — Native Apple Silicon BitTorrent Client

**100% Free Forever • Zero Paywalls • Zero Ads • Zero Telemetry • Apache-2.0 Open Source**

Slipstream unites Transmission's native Apple Silicon footprint (**4.23 MiB `.dmg`**) with qBittorrent's automation depth—while eliminating five distinctly macOS failure modes:

1. **Zero-Leak Smart VPN Sentinel (`slipstream-net`)**: Kernel-enforced `IP_BOUND_IF (25)` / `IPV6_BOUND_IF (125)` socket binding with automatic `utun` detection (filtering Apple's internal `utun0`), real-time `SCDynamicStore` + `NSWorkspaceDidWakeNotification` hot-rebinding, and macOS Tahoe DNS interface-ranking leak detection.
2. **Dual-Strategy Memory-Safe Rust Engine (`crates/librqbit` + `slipstream-mse`)**: Pure-Rust BitTorrent core isolated behind the `TorrentEngine` async trait, extended with Diffie-Hellman + RC4 MSE/PE protocol encryption (`Prefer` / `Require` / `Off`) with subgroup-confinement key validation (`1 < K < P - 1`), BEP-3 Rarest-First piece selection, and strict BEP-27 private-torrent enforcement (`-SL1000-` peer ID, `Slipstream/1.0.0`).
3. **Instant IINA / VLC HTTP 206 Byte-Range Streamer + Watch & Purge**: Per-session 256-bit capability-token protected localhost HTTP 206 server with eager first/final 2% (`moov` atom / MKV Cues) pre-fetching and optional Ephemeral Scratch Mode.
4. **Zero-Python Native Search & `*arr` Automation**: Built-in pure-Rust Torznab (Prowlarr/Jackett) XML client, BYO Cardigann v11/v12 YAML interpreter, RSS regex auto-downloader, Watch folders, and drop-in qBittorrent Web API v2 compatibility (`http://127.0.0.1:51414/api/v2`) for Sonarr, Radarr, and Prowlarr.
5. **MacBook Power, Thermal, Disk & Malware Guards**: Direct IOKit `IOPMAssertionCreateWithName` sleep guard with battery floor & `NSProcessInfo.thermalState` auto-release, `statvfs` Low-Disk Space Guard, `com.apple.quarantine` `xattr` stamping, and pre-download Malware File-Tree Shield against `macOS.Bkdr.Activator` mixed-media droppers.

---

## Build & Run

```bash
# Install UI dependencies
npm install

# Run full Rust unit & E2E verification suite (MSE Require, IP_BOUND_IF, HTTP 206, qBit v2 API, 0600 Unix Socket)
cargo test -p slipstream-mse -p slipstream-net -p slipstream-core
cargo test -p librqbit piece_tracker

# Launch interactive development window
npm run tauri dev

# Build LTO-optimized Apple Silicon ARM64 .app, .dmg, and headless CLI
npx tauri build --bundles app,dmg
cargo build --release --bin slipstream-cli
```

## Headless Menu Bar Boot & Unix Socket CLI

```bash
# Launch strictly headless in Menu Bar (zero WKWebView allocated, <25 MB target)
./target/release/bundle/macos/Slipstream.app/Contents/MacOS/slipstream --headless

# Control daemon over 0600 Unix domain socket (~/Library/Application Support/com.slipstream.app/ipc.sock)
./target/release/slipstream-cli status
./target/release/slipstream-cli vpn
./target/release/slipstream-cli add "magnet:?xt=urn:btih:..." --stream --purge
```
