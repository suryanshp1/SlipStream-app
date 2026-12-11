# Slipstream MCP Search & Download Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add a zero-dependency, pure-Rust Model Context Protocol (MCP) `stdio` server (`slipstream-cli mcp`) over Slipstream's `0600` Unix domain socket (`ipc.sock`) so AI agents can safely search torrents, inspect file trees for malware, check VPN status, and queue/control downloads.

**Architecture:** Extend `UnixSocketCommand` in `crates/slipstream-core/src/services.rs` with backward-compatible `Preview` and rich `Search`/`Add` options, implement a dependency-free JSON-RPC 2.0 MCP `stdio` module (`crates/slipstream-core/src/mcp.rs`) decoupled behind an `McpBackend` trait for offline TDD, and expose it as `slipstream-cli mcp` in `src-tauri/src/bin/slipstream_cli.rs`.

**Tech Stack:** Rust 2021 (`tokio`, `serde`, `serde_json`, `async-trait`, `anyhow`), existing `0600` Unix socket IPC (`ipc.sock`), zero new Cargo or NPM dependencies.

## Global Constraints

- Zero new Cargo or NPM dependencies (`Cargo.toml` release profile: `opt-level = "z"`, `lto = true`, `codegen-units = 1`, `strip = true`, `panic = "abort"`).
- Never wake or allocate `WKWebView`; all MCP operations run over `ipc.sock` (`~/Library/Application Support/com.slipstream.app/ipc.sock`).
- Preserve VPN Sentinel kill-switch (`ShieldStatus::HaltedBlocked`), Malware File-Tree Shield (`MalwareScanReport`), `com.apple.quarantine` xattr stamping, Zero Telemetry, and Grokster Safe Harbor (no bundled trackers/sites).
- Maintain 100% backward compatibility with existing `UnixSocketCommand` JSON payloads (Raycast extension, Apple Shortcuts, CLI).
- In `mcp` mode, `stdout` is strictly reserved for JSON-RPC 2.0 lines; diagnostics/errors go to `stderr` or JSON-RPC responses.

---

### Task 1: Backward-Compatible `UnixSocketCommand` Extensions (`Preview`, `Search` filters, `Add` options)

**Files:**
- Modify: `crates/slipstream-core/src/services.rs:837-1085`

**Interfaces:**
- Produces:
  - `UnixSocketCommand::Preview { target: String, save_path: Option<String> }`
  - `UnixSocketCommand::Add` extended with `#[serde(default)]` fields: `paused: Option<bool>`, `selected_files: Option<Vec<usize>>`, `save_path: Option<String>`, `category: Option<String>`
  - `UnixSocketCommand::Search` extended with `#[serde(default)]` fields: `sort_by: Option<String>`, `min_seeders: Option<u32>`, `deep: Option<bool>`

- [ ] **Step 1: Write failing unit tests in `crates/slipstream-core/src/services.rs`** verifying legacy `Add` / `Search` JSON payloads without new fields still deserialize, and `Preview` / extended `Add` / `Search` payloads round-trip cleanly.
- [ ] **Step 2: Run `cargo test -p slipstream-core services::tests` to verify RED.**
- [ ] **Step 3: Update `UnixSocketCommand` and `dispatch_unix_command` in `crates/slipstream-core/src/services.rs`** to handle `Preview` (via `daemon.engine().preview_intake`) and forward the new optional `Add`/`Search` fields.
- [ ] **Step 4: Run `cargo test -p slipstream-core services::tests` to verify GREEN.**

---

### Task 2: Pure-Rust MCP `stdio` Server (`crates/slipstream-core/src/mcp.rs`)

**Files:**
- Create: `crates/slipstream-core/src/mcp.rs`
- Modify: `crates/slipstream-core/src/lib.rs`

**Interfaces:**
- Consumes: `UnixSocketCommand`, `UnixSocketResponse`, `send_unix_socket_command` from `crate::services`; `ThreatSeverity`, `MalwareScanReport` from `crate::security`; `IntakePreview` from `crate::engine`; `SearchCategory`, `SearchResponse` from `crate::search`.
- Produces:
  - `#[async_trait] pub trait McpBackend: Send + Sync`
  - `pub struct UnixSocketMcpBackend`
  - `pub async fn process_mcp_line(line: &str, backend: &dyn McpBackend) -> Option<serde_json::Value>`
  - `pub async fn run_stdio_server_with_io<R, W>(reader: R, writer: W, backend: &dyn McpBackend) -> anyhow::Result<()>`
  - `pub async fn run_stdio_mcp_server(socket_path: PathBuf) -> anyhow::Result<()>`
  - Tools: `vpn_status`, `search_torrents`, `inspect_torrent`, `download_torrent`, `list_transfers`, `control_transfer`.

- [ ] **Step 1: Create `crates/slipstream-core/src/mcp.rs` skeleton + failing TDD unit tests** covering JSON-RPC lifecycle (`initialize`, `ping`, `notifications/initialized`, parse/method/param errors), `tools/list`, `search_torrents` sanitization & truncation, `inspect_torrent` preview, `download_torrent` safe defaults (`paused: true` by default, scheme validation, `HighRisk` pure-executable block, mixed-media safe-index auto-selection, `Caution` block unless `allow_executables: true`, `Clean` pass-through), and `run_stdio_server_with_io` duplex stream test.
- [ ] **Step 2: Export `pub mod mcp;` in `crates/slipstream-core/src/lib.rs` and run `cargo test -p slipstream-core mcp::tests` to verify RED.**
- [ ] **Step 3: Implement the JSON-RPC 2.0 dispatcher, input validators, untrusted text sanitizer, pre-flight Malware Shield gate, and `stdio` loop in `crates/slipstream-core/src/mcp.rs`.**
- [ ] **Step 4: Run `cargo test -p slipstream-core mcp::tests` to verify GREEN.**

---

### Task 3: Wire `slipstream-cli mcp` & Update Documentation

**Files:**
- Modify: `src-tauri/src/bin/slipstream_cli.rs`
- Modify: `README.md`

**Interfaces:**
- Consumes: `slipstream_core::mcp::run_stdio_mcp_server`

- [ ] **Step 1: Add `mcp` subcommand and help text to `src-tauri/src/bin/slipstream_cli.rs`** (preserving `--socket <path>` override and keeping `stdout` strictly clean for JSON-RPC).
- [ ] **Step 2: Document `slipstream-cli mcp` and an example `mcpServers` config in `README.md`.**
- [ ] **Step 3: Verify `slipstream-cli` compiles and `--help` includes `mcp`.**

---

### Task 4: Full Verification

- [ ] **Step 1: Run `cargo test --workspace`** and confirm all unit + E2E tests pass with zero failures.
- [ ] **Step 2: Run `npm run build`** and confirm the Svelte 5 / Vite frontend still builds cleanly.
