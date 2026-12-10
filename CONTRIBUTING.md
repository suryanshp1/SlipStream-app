# Contributing to Slipstream

Thank you for your interest in contributing to Slipstream!

## Prerequisites

- **macOS 13.0+** (Apple Silicon `aarch64-apple-darwin` recommended)
- **Xcode Command Line Tools** (`xcode-select --install`)
- **Rust** (stable toolchain via [rustup](https://rustup.rs/))
- **Node.js 22+** and `npm`

## Local Development Setup

1. Clone the repository and install frontend dependencies:
   ```bash
   npm install
   ```

2. Run the Rust test suite:
   ```bash
   cargo test --workspace
   ```

3. Launch the Tauri development app:
   ```bash
   npm run tauri dev
   ```

4. Build a release `.dmg` locally:
   ```bash
   ./scripts/build-dmg.sh
   ```

## Workspace Structure

- `src/` — Svelte 5 + TypeScript frontend
- `src-tauri/` — Tauri v2 host, macOS native integrations, and `slipstream-cli`
- `crates/slipstream-core/` — Core BitTorrent engine abstraction, HTTP 206 streamer, automation, and security guards
- `crates/slipstream-net/` — Smart VPN Sentinel (`IP_BOUND_IF` / `IPV6_BOUND_IF`, `SCDynamicStore`, DNS leak checks)
- `crates/slipstream-mse/` — Diffie-Hellman + RC4 MSE/PE protocol encryption
- `crates/librqbit/` — Pure-Rust BitTorrent engine fork
- `scripts/` — Build and packaging scripts

## Pull Request Guidelines

- Keep pull requests focused on a single feature or bug fix.
- Ensure `cargo test --workspace` and `npm run build` pass before opening a PR.
- Add unit or integration tests for new engine, networking, or security behavior.
- Never commit secrets, signing keys (`.p8`, `.p12`), or build artifacts.
- By contributing, you agree that your contributions will be licensed under the [Apache-2.0 License](LICENSE).
