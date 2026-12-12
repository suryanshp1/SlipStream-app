<div align="center">

<img src="src-tauri/icons/128x128@2x.png" alt="Slipstream Icon" width="112" height="112" />

# Slipstream

**A native Apple Silicon BitTorrent client built for speed, privacy, and zero bloat.**

[![Platform](https://img.shields.io/badge/platform-macOS%2013%2B%20(Apple%20Silicon)-000000?style=flat-square&logo=apple&logoColor=white)](https://github.com/suryanshp1/SlipStream-app)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue?style=flat-square)](LICENSE)
[![Built With](https://img.shields.io/badge/built%20with-Rust%20%2B%20Tauri%20v2%20%2B%20Svelte%205-orange?style=flat-square)](Cargo.toml)
[![Price](https://img.shields.io/badge/price-100%25%20Free%20Forever-brightgreen?style=flat-square)](#)

**100% Free Forever • Zero Paywalls • Zero Ads • Zero Telemetry • Apache-2.0 Open Source**

[Features](#-why-slipstream) • [Architecture](#-architecture) • [Installation](#-installation) • [CLI & Automation](#-headless-mode--cli) • [Build from Source](#-build-from-source) • [Contributing](CONTRIBUTING.md)

</div>

---

## ⚡ Why Slipstream?

Slipstream pairs Transmission's native, lightweight macOS footprint (**sub-5 MiB `.dmg`**) with qBittorrent's automation depth—while eliminating five distinctly macOS failure modes:

| Capability | What Slipstream Does |
| :--- | :--- |
| **🛡️ Zero-Leak Smart VPN Sentinel** | Kernel-enforced `IP_BOUND_IF (25)` / `IPV6_BOUND_IF (125)` socket binding with automatic `utun` detection (filtering Apple's internal `utun0`), real-time `SCDynamicStore` + `NSWorkspaceDidWakeNotification` hot-rebinding, and macOS Tahoe DNS interface-ranking leak detection. |
| **🦀 Memory-Safe Pure-Rust Engine** | Pure-Rust BitTorrent core (`crates/librqbit`) isolated behind an async `TorrentEngine` trait, extended with Diffie-Hellman + RC4 MSE/PE protocol encryption (`Prefer` / `Require` / `Off`), subgroup-confinement key validation (`1 < K < P - 1`), BEP-3 Rarest-First piece selection, and strict BEP-27 private-torrent enforcement (`-SL1000-` peer ID, `Slipstream/1.0.0`). |
| **🎬 Instant IINA / VLC Streaming** | Per-session 256-bit capability-token protected localhost HTTP `206` byte-range server with eager first/final 2% (`moov` atom / MKV Cues) pre-fetching and optional **Watch & Purge** (Ephemeral Scratch Mode). |
| **🤖 Zero-Python Search & `*arr` Sync** | Built-in pure-Rust Torznab (Prowlarr/Jackett) XML client, BYO Cardigann v11/v12 YAML interpreter, RSS regex auto-downloader, Watch folders, and drop-in qBittorrent Web API v2 compatibility (`http://127.0.0.1:51414/api/v2`) for Sonarr, Radarr, and Prowlarr. |
| **🔋 MacBook Power, Thermal & Malware Guards** | Direct IOKit `IOPMAssertionCreateWithName` sleep guard with battery floor & `NSProcessInfo.thermalState` auto-release, `statvfs` Low-Disk Space Guard, `com.apple.quarantine` `xattr` stamping, and pre-download Malware File-Tree Shield against `macOS.Bkdr.Activator` mixed-media droppers. |

---

## 🏗 Architecture

Slipstream separates its pure-Rust BitTorrent, networking, and encryption crates from the Tauri v2 host and Svelte 5 UI—allowing the daemon to run strictly headless in the macOS Menu Bar without allocating a `WKWebView`.

```mermaid
flowchart LR
    UI["Svelte 5 + TypeScript UI<br/>(Tauri WKWebView)"] -->|Tauri IPC| Host["src-tauri<br/>(Menu Bar + App Host)"]
    CLI["slipstream-cli /<br/>Raycast / Shortcuts"] -->|"0600 Unix Socket<br/>(ipc.sock)"| Host
    Arr["Sonarr / Radarr /<br/>Prowlarr"] -->|"qBit Web API v2<br/>127.0.0.1:51414"| Core

    Host --> Core["slipstream-core<br/>(TorrentEngine, HTTP 206, *arr, Guards)"]
    Core --> Engine["librqbit<br/>(Pure-Rust BitTorrent)"]
    Core --> MSE["slipstream-mse<br/>(DH + RC4 MSE/PE)"]
    Core --> Net["slipstream-net<br/>(IP_BOUND_IF, SCDynamicStore, DNS Check)"]
    Core -->|"HTTP 206 + 256-bit Token"| Player["IINA / VLC"]
```

### Workspace Layout

- [`src/`](src/) — Svelte 5 + TypeScript frontend (Vite 7, Lucide icons)
- [`src-tauri/`](src-tauri/) — Tauri v2 host, macOS native integrations, and `slipstream-cli`
- [`crates/slipstream-core/`](crates/slipstream-core/) — Core `TorrentEngine` abstraction, HTTP 206 streamer, Torznab/Cardigann, RSS, qBit v2 API, and security/power guards
- [`crates/slipstream-net/`](crates/slipstream-net/) — Smart VPN Sentinel (`IP_BOUND_IF` / `IPV6_BOUND_IF`, `SCDynamicStore`, DNS leak checks)
- [`crates/slipstream-mse/`](crates/slipstream-mse/) — Diffie-Hellman + RC4 MSE/PE protocol encryption
- [`crates/librqbit/`](crates/librqbit/) — Pure-Rust BitTorrent engine fork
- [`raycast-extension/`](raycast-extension/) — Raycast extension for managing transfers, VPN lock checks, and IINA streaming
- [`apple-shortcuts/`](apple-shortcuts/) — Shell runner for Apple Shortcuts integration
- [`scripts/`](scripts/) — Signed & notarized `.dmg` packaging scripts

---

## 📦 Installation

### Requirements
- **macOS 13.0 (Ventura) or later**
- **Apple Silicon** (`arm64` / M-series)

### Option 1: Download `.dmg`
Grab the latest `Slipstream_<version>_aarch64.dmg` (with accompanying `.sha256` checksum) from the [Releases](https://github.com/suryanshp1/SlipStream-app/releases) page, open it, and drag **Slipstream.app** to `/Applications`.

### Option 2: Homebrew Cask
Install `Slipstream.app` (and symlink `slipstream-cli` as `slipstream`) via the personal Homebrew tap:

```bash
brew tap suryanshp1/tap
brew install --cask slipstream
```

Because builds are ad-hoc signed (not notarized with an Apple Developer ID), clear the quarantine attribute if macOS Gatekeeper blocks first launch:

```bash
xattr -cr /Applications/Slipstream.app
```

The Cask definition lives at [`packaging/homebrew/slipstream.rb`](packaging/homebrew/slipstream.rb) and is synced automatically to `suryanshp1/homebrew-tap` on release.

---

## 🖥 Headless Mode & CLI

Launch Slipstream strictly headless in the macOS Menu Bar with **zero `WKWebView` allocated** (`<25 MB` memory target):

```bash
/Applications/Slipstream.app/Contents/MacOS/slipstream --headless
```

Control the running daemon over its `0600`-permissioned Unix domain socket (`~/Library/Application Support/com.slipstream.app/ipc.sock`) using `slipstream-cli` (pass `--json` for machine-readable output or `--socket <path>` for a custom socket):

```bash
# Inspect speeds, VPN Shield lock, and battery/disk guards
slipstream-cli status

# List active and queued torrents
slipstream-cli list

# Add a magnet or .torrent with sequential streaming + Watch & Purge
slipstream-cli add "magnet:?xt=urn:btih:..." --stream --purge

# Run a live kernel IP_BOUND_IF & macOS Tahoe DNS leak check
slipstream-cli vpn

# Stream an active transfer directly in IINA or VLC
slipstream-cli stream <id|hash> iina
```

<details>
<summary><strong>All <code>slipstream-cli</code> Commands</strong></summary>

| Command | Description |
| :--- | :--- |
| `status` | Show global speeds, VPN Shield lock, and battery/disk guard |
| `list` / `ls` | List active and queued torrents |
| `add <magnet-or-url> [--stream] [--purge]` | Add a magnet URI or `.torrent` path |
| `pause <id\|hash\|all>` | Pause a specific torrent or all transfers |
| `resume <id\|hash\|all>` | Resume a specific torrent or all transfers |
| `alt-speed` | Toggle Turtle / Alt-Speed bandwidth limiter |
| `vpn` | Run live kernel `IP_BOUND_IF` & macOS Tahoe DNS leak check |
| `stream <id\|hash> [iina\|vlc]` | Launch HTTP 206 byte-range stream in IINA or VLC |
| `search <query>` | Search across built-in engines + Torznab / Cardigann |
| `mcp` | Run Model Context Protocol (`stdio`) server for AI agents over `ipc.sock` |

</details>

### Raycast, Apple Shortcuts & MCP (AI Agents)
- **Raycast**: Load [`raycast-extension/`](raycast-extension/) to view transfers, add magnets, verify the VPN kernel lock, and launch IINA streams without waking the UI.
- **Apple Shortcuts**: Use [`apple-shortcuts/slipstream-shortcut-runner.sh`](apple-shortcuts/slipstream-shortcut-runner.sh) in a **Run Shell Script** action to automate transfers over `ipc.sock`.
- **MCP (`stdio`)**: Connect Claude Desktop, Cursor, Antigravity, or any MCP host directly over `ipc.sock` (`vpn_status`, `search_torrents`, `inspect_torrent`, `download_torrent` paused-by-default with Malware Shield gate, `list_transfers`, `control_transfer`):
  ```json
  {
    "mcpServers": {
      "slipstream": {
        "command": "slipstream-cli",
        "args": ["mcp"]
      }
    }
  }
  ```

---

## 🛠 Build from Source

### Prerequisites
- **macOS 13.0+** (Apple Silicon `aarch64-apple-darwin` recommended)
- **Xcode Command Line Tools** (`xcode-select --install`)
- **Rust** (stable toolchain via [rustup](https://rustup.rs/))
- **Node.js 22+** and `npm`

### Development & Testing

```bash
# 1. Install frontend dependencies
npm install

# 2. Run the Rust security, MSE/PE, VPN bind & core test suites
cargo test --workspace
cargo test -p librqbit piece_tracker

# 3. Launch the interactive Tauri development window
npm run tauri dev
```

### Release Build & `.dmg` Packaging

```bash
# Build LTO-optimized Apple Silicon .app, .dmg, and headless CLI
npx tauri build --bundles app,dmg
cargo build --release --bin slipstream-cli

# Or use the full packaging script (outputs to ./release/)
./scripts/build-dmg.sh
```

---

## 🤝 Contributing & Security

- Contributions are welcome! See [CONTRIBUTING.md](CONTRIBUTING.md) and our [Code of Conduct](CODE_OF_CONDUCT.md).
- To report a security vulnerability responsibly, please see [SECURITY.md](SECURITY.md).

## 📄 License

Slipstream is open-source software licensed under the [Apache License 2.0](LICENSE).
