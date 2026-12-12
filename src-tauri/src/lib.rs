//! Slipstream macOS Tauri v2 Application Shell.
//!
//! Enforces PRD Section 4.2 & 4.4 Performance Rules:
//! - **Four-Path Communication Contract**:
//!   1. Control Plane (`#[tauri::command]`) — typed low-frequency actions only.
//!   2. Real-Time Telemetry Plane (`tauri::ipc::Channel`) — 4 Hz (250 ms) viewport-scoped delta stream;
//!      halts serialization completely (0% UI CPU) when window closes.
//!   3. Binary Asset Plane (`slipstream-asset://`) — async off-thread asset protocol.
//!   4. External Ecosystem Plane (`127.0.0.1` axum HTTP 206 + `0600` Unix domain socket).
//! - **True Zero-Footprint Background Mode**:
//!   - Closing the main window allows Tauri/WebKit to **destroy** `WKWebView` completely while
//!     `RunEvent::ExitRequested { api.prevent_exit() }` keeps the Rust Tokio daemon & Menu Bar HUD alive.
//!   - Launching with `--headless` / Login Items creates zero `WKWebView` (eliminating WebKit's
//!     8–80s hidden-window first-frame stall).

use std::{
    io::{BufRead, BufReader as StdBufReader, Write},
    os::unix::net::UnixStream as StdUnixStream,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

use parking_lot::RwLock;
use slipstream_core::{
    normalize_open_target,
    search::{
        parse_cardigann_definition_summary, CardigannSummary, SearchCategory, SearchQueryRequest,
        SearchResponse, SearchResultItem, SearchStreamEvent, TorznabIndexerConfig,
    },
    services::{
        default_ipc_socket_path, launch_external_media_player, StreamLaunchResult, UnixSocketCommand,
    },
    AddRequest, AppSettings, DaemonUiEvent, IntakePreview, NetworkInterfaceInfo,
    NetworkTransparencyReport, ShieldStatus, SlipstreamDaemon, TelemetrySnapshot, TorrentEngine,
    TorrentInspectorDetail, TorrentSummary, VpnDiagnostics,
};
use tauri::{
    http::{Response as HttpResponse, StatusCode},
    image::Image,
    ipc::Channel,
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, RunEvent, State, TitleBarStyle, WebviewUrl, WebviewWindowBuilder,
};
use tokio::process::Command;
use tracing::info;

pub struct AppState {
    pub daemon: Arc<SlipstreamDaemon>,
    pub viewport: Arc<RwLock<Option<(usize, usize)>>>,
    pub telemetry_cancel: Arc<AtomicBool>,
    pub pending_opens: Arc<RwLock<Vec<String>>>,
}

fn try_forward_to_running_instance(headless_boot: bool, open_targets: &[String]) -> bool {
    let sock_path = default_ipc_socket_path();
    let Ok(mut stream) = StdUnixStream::connect(&sock_path) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));

    let send_one = |s: &mut StdUnixStream, cmd: &UnixSocketCommand| -> bool {
        let Ok(mut bytes) = serde_json::to_vec(cmd) else {
            return false;
        };
        bytes.push(b'\n');
        if s.write_all(&bytes).is_err() {
            return false;
        }
        let mut reader = StdBufReader::new(s);
        let mut line = String::new();
        reader.read_line(&mut line).is_ok() && !line.is_empty()
    };

    if open_targets.is_empty() {
        let cmd = if headless_boot {
            UnixSocketCommand::Status
        } else {
            UnixSocketCommand::FocusWindow
        };
        return send_one(&mut stream, &cmd);
    }

    let mut any_ok = false;
    for target in open_targets {
        if send_one(
            &mut stream,
            &UnixSocketCommand::OpenInput {
                input: target.clone(),
            },
        ) {
            any_ok = true;
        }
    }
    any_ok
}

fn queue_open_target(app: &AppHandle, target: String) {
    if let Some(state) = app.try_state::<AppState>() {
        state.pending_opens.write().push(target.clone());
    }
    create_or_focus_main_window(app);
    let _ = app.emit("slipstream://open-intake", target);
}

fn format_speed_short(bps: u64) -> String {
    if bps == 0 {
        return "0 KB/s".to_string();
    }
    let kib = bps as f64 / 1024.0;
    if kib < 1024.0 {
        format!("{:.0} KB/s", kib)
    } else {
        format!("{:.1} MB/s", kib / 1024.0)
    }
}

fn format_speed_compact(bps: u64) -> String {
    if bps == 0 {
        return "0B".to_string();
    }
    if bps < 1024 {
        return format!("{bps}B");
    }
    let kib = bps as f64 / 1024.0;
    if kib < 1024.0 {
        format!("{:.0}K", kib)
    } else if kib < 1024.0 * 1024.0 {
        format!("{:.1}M", kib / 1024.0)
    } else {
        format!("{:.1}G", kib / (1024.0 * 1024.0))
    }
}

fn shield_dot(status: ShieldStatus) -> &'static str {
    match status {
        ShieldStatus::LockedVerified => "🟢",
        ShieldStatus::RebindingOrWarning => "🟡",
        ShieldStatus::HaltedBlocked => "🔴",
        ShieldStatus::Unlocked => "⚪",
    }
}

fn format_tray_title(status: ShieldStatus, down_bps: u64, up_bps: u64) -> String {
    let dot = shield_dot(status);
    match (down_bps > 0, up_bps > 0) {
        (false, false) => dot.to_string(),
        (true, false) => format!("{dot} ↓{}", format_speed_compact(down_bps)),
        (false, true) => format!("{dot} ↑{}", format_speed_compact(up_bps)),
        (true, true) => format!(
            "{dot} ↓{} ↑{}",
            format_speed_compact(down_bps),
            format_speed_compact(up_bps)
        ),
    }
}

fn next_tray_title(
    status: ShieldStatus,
    down_bps: u64,
    up_bps: u64,
    active_downloads: usize,
    had_speed_title: bool,
    zero_speed_ticks: u8,
) -> (String, u8) {
    if down_bps == 0 && up_bps == 0 {
        let next_ticks = zero_speed_ticks.saturating_add(1);
        if active_downloads > 0 && had_speed_title && next_ticks < 2 {
            (format!("{} ↓0B", shield_dot(status)), next_ticks)
        } else {
            (shield_dot(status).to_string(), next_ticks)
        }
    } else {
        (format_tray_title(status, down_bps, up_bps), 0)
    }
}

fn format_vpn_hud_label(status: ShieldStatus, bound_iface: Option<&str>) -> String {
    match (status, bound_iface) {
        (ShieldStatus::LockedVerified, Some(iface)) => {
            format!("🟢 VPN Shield Locked: {} (IP_BOUND_IF)", iface)
        }
        (ShieldStatus::RebindingOrWarning, Some(iface)) => {
            format!("🟡 VPN Shield Warning on {} (Check DNS)", iface)
        }
        (ShieldStatus::HaltedBlocked, _) => {
            "🔴 VPN Disconnected — Fail-Closed (0 B/s)".to_string()
        }
        _ => "⚪ VPN Shield: Off (Standard Routing)".to_string(),
    }
}

fn format_speed_hud_label(
    down_bps: u64,
    up_bps: u64,
    active_downloads: usize,
    seeding_count: usize,
) -> String {
    if down_bps == 0 && up_bps == 0 && active_downloads == 0 && seeding_count == 0 {
        return "Transfers: Idle".to_string();
    }
    format!(
        "Transfers: ↓{} · ↑{} ({} down, {} seed)",
        format_speed_short(down_bps),
        format_speed_short(up_bps),
        active_downloads,
        seeding_count
    )
}

pub fn create_or_focus_main_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
        return;
    }

    let builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title("Slipstream")
        .inner_size(1220.0, 780.0)
        .min_inner_size(920.0, 580.0)
        .center()
        .title_bar_style(TitleBarStyle::Overlay)
        .hidden_title(true);

    match builder.build() {
        Ok(w) => {
            let _ = w.set_focus();
            info!("Created and focused WKWebView main window");
        }
        Err(e) => {
            tracing::error!("Failed to create main window: {e}");
        }
    }
}

// ============================================================================
// 1. Control Plane Commands (`#[tauri::command]`)
// ============================================================================

#[tauri::command]
async fn subscribe_telemetry(
    state: State<'_, AppState>,
    on_event: Channel<TelemetrySnapshot>,
) -> Result<(), String> {
    // Signal any prior loop to terminate, then start fresh 4 Hz (250 ms) stream
    state.telemetry_cancel.store(true, Ordering::Relaxed);
    tokio::time::sleep(Duration::from_millis(20)).await;
    let cancel = Arc::new(AtomicBool::new(false));

    let daemon = state.daemon.clone();
    let viewport = state.viewport.clone();
    let global_cancel = state.telemetry_cancel.clone();
    global_cancel.store(false, Ordering::Relaxed);

    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_millis(250));
        loop {
            ticker.tick().await;
            if cancel.load(Ordering::Relaxed) || global_cancel.load(Ordering::Relaxed) {
                break;
            }
            let vp = *viewport.read();
            let snap = daemon.build_telemetry_snapshot(vp).await;
            if on_event.send(snap).is_err() {
                // WKWebView closed / destroyed — immediately halt serialization (0% UI CPU)
                info!("WKWebView telemetry channel closed — halting 4 Hz serialization (0% UI CPU)");
                break;
            }
        }
    });

    Ok(())
}

#[tauri::command]
fn set_viewport_window(
    state: State<'_, AppState>,
    start: Option<usize>,
    end: Option<usize>,
) {
    *state.viewport.write() = match (start, end) {
        (Some(s), Some(e)) => Some((s, e)),
        _ => None,
    };
}

#[tauri::command]
async fn preview_intake(
    state: State<'_, AppState>,
    req: AddRequest,
) -> Result<IntakePreview, String> {
    state
        .daemon
        .engine()
        .preview_intake(&req)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn add_torrent(
    state: State<'_, AppState>,
    req: AddRequest,
) -> Result<TorrentSummary, String> {
    state
        .daemon
        .engine()
        .add_torrent(req)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn inspect_torrent(
    state: State<'_, AppState>,
    id_or_hash: String,
) -> Result<TorrentInspectorDetail, String> {
    state
        .daemon
        .engine()
        .inspect_torrent(&id_or_hash)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn pause_torrent(state: State<'_, AppState>, id_or_hash: String) -> Result<(), String> {
    state
        .daemon
        .engine()
        .pause(&id_or_hash)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn resume_torrent(state: State<'_, AppState>, id_or_hash: String) -> Result<(), String> {
    state
        .daemon
        .engine()
        .resume(&id_or_hash)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn pause_all(state: State<'_, AppState>) -> Result<(), String> {
    state
        .daemon
        .engine()
        .pause_all()
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn resume_all(state: State<'_, AppState>) -> Result<(), String> {
    state
        .daemon
        .engine()
        .resume_all()
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn delete_torrent(
    state: State<'_, AppState>,
    id_or_hash: String,
    delete_files: bool,
) -> Result<(), String> {
    state
        .daemon
        .engine()
        .delete(&id_or_hash, delete_files)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn set_sequential(
    state: State<'_, AppState>,
    id_or_hash: String,
    sequential: bool,
) -> Result<(), String> {
    state
        .daemon
        .engine()
        .set_sequential(&id_or_hash, sequential)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn update_selected_files(
    state: State<'_, AppState>,
    id_or_hash: String,
    files: Vec<usize>,
) -> Result<(), String> {
    state
        .daemon
        .engine()
        .update_selected_files(&id_or_hash, files)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn stream_torrent(
    state: State<'_, AppState>,
    id_or_hash: String,
    file_index: Option<usize>,
    player: Option<String>,
    watch_and_purge: bool,
) -> Result<StreamLaunchResult, String> {
    let pref = player.or_else(|| Some(state.daemon.settings().preferred_player));
    launch_external_media_player(
        state.daemon.clone(),
        &id_or_hash,
        file_index,
        pref.as_deref(),
        watch_and_purge,
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn reveal_in_finder(path: String) -> Result<(), String> {
    let p = PathBuf::from(&path);
    if p.is_file() {
        Command::new("/usr/bin/open")
            .args(["-R", &path])
            .spawn()
            .map_err(|e| e.to_string())?;
    } else {
        Command::new("/usr/bin/open")
            .arg(&path)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
async fn quicklook_preview(path: String) -> Result<(), String> {
    Command::new("/usr/bin/qlmanage")
        .args(["-p", &path])
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
fn get_settings(state: State<'_, AppState>) -> AppSettings {
    state.daemon.settings()
}

#[tauri::command]
async fn save_settings(
    state: State<'_, AppState>,
    settings: AppSettings,
) -> Result<AppSettings, String> {
    state
        .daemon
        .update_settings(settings)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn toggle_alt_speed(state: State<'_, AppState>) -> Result<bool, String> {
    Ok(state.daemon.toggle_alt_speed().await)
}

#[tauri::command]
fn list_network_interfaces(state: State<'_, AppState>) -> Result<Vec<NetworkInterfaceInfo>, String> {
    state.daemon.list_interfaces().map_err(|e| e.to_string())
}

#[tauri::command]
async fn run_vpn_leak_test(state: State<'_, AppState>) -> Result<VpnDiagnostics, String> {
    Ok(state.daemon.run_vpn_diagnostics().await)
}

#[tauri::command]
async fn search_indexers(
    state: State<'_, AppState>,
    query: String,
) -> Result<Vec<SearchResultItem>, String> {
    Ok(state.daemon.search(&query).await)
}

#[tauri::command]
async fn search_torrents(
    state: State<'_, AppState>,
    req: SearchQueryRequest,
) -> Result<SearchResponse, String> {
    state
        .daemon
        .search_structured(req)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn search_torrents_stream(
    state: State<'_, AppState>,
    req: SearchQueryRequest,
    on_event: Channel<SearchStreamEvent>,
) -> Result<(), String> {
    state
        .daemon
        .search_stream(req, |ev| {
            let _ = on_event.send(ev);
        })
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn browse_trending(
    state: State<'_, AppState>,
    category: SearchCategory,
    limit: Option<usize>,
) -> Result<SearchResponse, String> {
    state
        .daemon
        .browse_trending(category, limit)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn test_torznab_indexer(
    state: State<'_, AppState>,
    indexer: TorznabIndexerConfig,
) -> Result<String, String> {
    state
        .daemon
        .test_torznab_indexer(&indexer)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn validate_cardigann_yaml(yaml: String) -> Result<CardigannSummary, String> {
    parse_cardigann_definition_summary(&yaml).map_err(|e| e.to_string())
}

#[tauri::command]
fn take_pending_opens(state: State<'_, AppState>) -> Vec<String> {
    std::mem::take(&mut *state.pending_opens.write())
}

#[tauri::command]
fn get_network_transparency(state: State<'_, AppState>) -> NetworkTransparencyReport {
    state.daemon.network_transparency_report()
}

// ============================================================================
// Application Entrypoint, Custom URI Protocol, Menu Bar HUD & Zero-Footprint Lifecycle
// ============================================================================

pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info,librqbit=warn")),
        )
        .init();

    let headless_boot = std::env::args().any(|a| a == "--headless" || a == "--background");
    let open_targets: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| !a.starts_with('-'))
        .filter_map(|a| normalize_open_target(&a))
        .collect();

    if try_forward_to_running_instance(headless_boot, &open_targets) {
        info!("Forwarded launch to active Slipstream instance via ipc.sock");
        return;
    }

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("Failed to start Tokio runtime");

    let daemon = rt
        .block_on(SlipstreamDaemon::boot(None))
        .expect("Failed to initialize Slipstream daemon");

    tauri::async_runtime::set(rt.handle().clone());

    let daemon_for_tray = daemon.clone();

    let app = tauri::Builder::default()
        // 3. Binary Asset Plane (`slipstream-asset://`) — serves local media thumbnails / previews off JS thread
        .register_asynchronous_uri_scheme_protocol("slipstream-asset", move |_ctx, request, responder| {
            let uri_path = request.uri().path().trim_start_matches('/').to_string();
            let decoded = urlencoding::decode(&uri_path)
                .map(|c| c.into_owned())
                .unwrap_or(uri_path);
            tauri::async_runtime::spawn(async move {
                match tokio::fs::read(&decoded).await {
                    Ok(bytes) => {
                        let resp = HttpResponse::builder()
                            .status(StatusCode::OK)
                            .header("Access-Control-Allow-Origin", "*")
                            .body(bytes)
                            .unwrap();
                        responder.respond(resp);
                    }
                    Err(_) => {
                        let resp = HttpResponse::builder()
                            .status(StatusCode::NOT_FOUND)
                            .body(Vec::new())
                            .unwrap();
                        responder.respond(resp);
                    }
                }
            });
        })
        .manage(AppState {
            daemon: daemon.clone(),
            viewport: Arc::new(RwLock::new(None)),
            telemetry_cancel: Arc::new(AtomicBool::new(false)),
            pending_opens: Arc::new(RwLock::new(open_targets.clone())),
        })
        .setup(move |app| {
            setup_macos_menu_bar_tray(app.handle(), daemon_for_tray.clone())?;

            let mut ui_rx = daemon.subscribe_ui_events();
            let ui_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                while let Ok(ev) = ui_rx.recv().await {
                    match ev {
                        DaemonUiEvent::FocusWindow => create_or_focus_main_window(&ui_handle),
                        DaemonUiEvent::OpenInput(target) => queue_open_target(&ui_handle, target),
                    }
                }
            });

            // Rule 2 (PRD Section 4.4): Never initialize a hidden WebView!
            // Create main window ONLY on interactive launch; skip completely on `--headless` login boot.
            if !headless_boot || !open_targets.is_empty() {
                create_or_focus_main_window(app.handle());
            } else {
                info!("Headless Login-Item boot: zero WKWebView allocated (<25 MB Menu Bar mode)");
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            subscribe_telemetry,
            set_viewport_window,
            take_pending_opens,
            preview_intake,
            add_torrent,
            inspect_torrent,
            pause_torrent,
            resume_torrent,
            pause_all,
            resume_all,
            delete_torrent,
            set_sequential,
            update_selected_files,
            stream_torrent,
            reveal_in_finder,
            quicklook_preview,
            get_settings,
            save_settings,
            toggle_alt_speed,
            list_network_interfaces,
            run_vpn_leak_test,
            search_indexers,
            search_torrents,
            search_torrents_stream,
            browse_trending,
            test_torznab_indexer,
            validate_cardigann_yaml,
            get_network_transparency,
        ])
        .build(tauri::generate_context!())
        .expect("Error building Slipstream Tauri application");

    let should_really_quit = Arc::new(AtomicBool::new(false));
    let quit_flag_ref = should_really_quit.clone();

    // Store quit flag in app state so Tray "Quit Slipstream" menu item can trigger clean exit
    app.manage(QuitFlag(quit_flag_ref));

    app.run(move |app_handle, event| match event {
        // Rule 1 (PRD Section 4.4): True Zero-Footprint Background Mode!
        // When the user closes the last window, WKWebView is completely destroyed (~60 MiB freed),
        // while `api.prevent_exit()` keeps the Rust BitTorrent daemon & Menu Bar HUD running.
        RunEvent::ExitRequested { api, .. } => {
            let quit = app_handle
                .try_state::<QuitFlag>()
                .map(|q| q.0.load(Ordering::Relaxed))
                .unwrap_or(false);
            if !quit {
                api.prevent_exit();
                info!("Main window destroyed — Slipstream running in Zero-Footprint Menu Bar mode");
            }
        }
        #[cfg(target_os = "macos")]
        RunEvent::Reopen {
            has_visible_windows,
            ..
        } => {
            if !has_visible_windows {
                create_or_focus_main_window(app_handle);
            }
        }
        #[cfg(target_os = "macos")]
        RunEvent::Opened { urls } => {
            for url in urls {
                if let Some(target) = normalize_open_target(url.as_str()) {
                    queue_open_target(app_handle, target);
                }
            }
        }
        _ => {}
    });
}

struct QuitFlag(Arc<AtomicBool>);

fn setup_macos_menu_bar_tray(
    app: &AppHandle,
    daemon: Arc<SlipstreamDaemon>,
) -> tauri::Result<()> {
    let open_item = MenuItem::with_id(app, "open_window", "Open Slipstream", true, None::<&str>)?;
    let vpn_item = MenuItem::with_id(
        app,
        "vpn_hud",
        "VPN Shield: Unlocked (Standard Routing)",
        false,
        None::<&str>,
    )?;
    let speed_item = MenuItem::with_id(app, "speed_hud", "Transfers: Idle", false, None::<&str>)?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let pause_all_item = MenuItem::with_id(app, "pause_all", "Pause All Transfers", true, None::<&str>)?;
    let resume_all_item = MenuItem::with_id(app, "resume_all", "Resume All Transfers", true, None::<&str>)?;
    let alt_speed_item = MenuItem::with_id(app, "toggle_alt", "Toggle Turtle / Alt-Speed", true, None::<&str>)?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let quit_item = MenuItem::with_id(app, "quit_app", "Quit Slipstream", true, None::<&str>)?;

    let menu = Menu::with_items(
        app,
        &[
            &open_item,
            &vpn_item,
            &speed_item,
            &sep1,
            &pause_all_item,
            &resume_all_item,
            &alt_speed_item,
            &sep2,
            &quit_item,
        ],
    )?;

    let tray_png = include_bytes!("../icons/tray.png");
    let icon = Image::from_bytes(tray_png)?;

    let daemon_menu = daemon.clone();
    let tray = TrayIconBuilder::with_id("slipstream-tray")
        .icon_templated(icon)
        .tooltip("Slipstream — Native BitTorrent")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app_handle, ev| match ev.id().as_ref() {
            "open_window" => {
                create_or_focus_main_window(app_handle);
            }
            "pause_all" => {
                let d = daemon_menu.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = d.engine().pause_all().await;
                });
            }
            "resume_all" => {
                let d = daemon_menu.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = d.engine().resume_all().await;
                });
            }
            "toggle_alt" => {
                let d = daemon_menu.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = d.toggle_alt_speed().await;
                });
            }
            "quit_app" => {
                if let Some(q) = app_handle.try_state::<QuitFlag>() {
                    q.0.store(true, Ordering::Relaxed);
                }
                app_handle.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray_icon, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                create_or_focus_main_window(tray_icon.app_handle());
            }
        })
        .build(app)?;

    // Ambient Menu Bar live speed + VPN Shield dot updater (every 2s, near-zero CPU).
    // Uses compact speed formatting and change-guarded AppKit updates with 1-tick zero-speed
    // hysteresis so transient 0 B/s dips do not flap NSStatusItem width against the Mac notch.
    tauri::async_runtime::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(2));
        let mut last_title: Option<String> = None;
        let mut last_vpn_label: Option<String> = None;
        let mut last_speed_label: Option<String> = None;
        let mut zero_speed_ticks: u8 = 0;

        loop {
            interval.tick().await;
            let snap = daemon.build_telemetry_snapshot(Some((0, 0))).await;

            let had_speed_title = last_title
                .as_deref()
                .is_some_and(|t| t.contains('↓') || t.contains('↑'));
            let (title, next_zero_ticks) = next_tray_title(
                snap.shield_status,
                snap.global_download_bps,
                snap.global_upload_bps,
                snap.active_downloads,
                had_speed_title,
                zero_speed_ticks,
            );
            zero_speed_ticks = next_zero_ticks;

            if last_title.as_deref() != Some(title.as_str()) {
                if tray.set_title(Some(&title)).is_ok() {
                    last_title = Some(title);
                }
            }

            let vpn_label = format_vpn_hud_label(
                snap.shield_status,
                snap.bound_vpn_interface.as_deref(),
            );
            if last_vpn_label.as_deref() != Some(vpn_label.as_str()) {
                if vpn_item.set_text(&vpn_label).is_ok() {
                    last_vpn_label = Some(vpn_label);
                }
            }

            let speed_label = format_speed_hud_label(
                snap.global_download_bps,
                snap.global_upload_bps,
                snap.active_downloads,
                snap.seeding_count,
            );
            if last_speed_label.as_deref() != Some(speed_label.as_str()) {
                if speed_item.set_text(&speed_label).is_ok() {
                    last_speed_label = Some(speed_label);
                }
            }
        }
    });

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_speed_compact_bounds_width() {
        assert_eq!(format_speed_compact(0), "0B");
        assert_eq!(format_speed_compact(512), "512B");
        assert_eq!(format_speed_compact(450 * 1024), "450K");
        assert_eq!(format_speed_compact(1_500_000), "1.4M");
        assert_eq!(format_speed_compact(2 * 1024 * 1024 * 1024), "2.0G");
    }

    #[test]
    fn test_format_tray_title_omits_zero_directions() {
        assert_eq!(format_tray_title(ShieldStatus::Unlocked, 0, 0), "⚪");
        assert_eq!(
            format_tray_title(ShieldStatus::LockedVerified, 1_500_000, 0),
            "🟢 ↓1.4M"
        );
        assert_eq!(
            format_tray_title(ShieldStatus::RebindingOrWarning, 0, 128 * 1024),
            "🟡 ↑128K"
        );
        assert_eq!(
            format_tray_title(ShieldStatus::HaltedBlocked, 256 * 1024, 64 * 1024),
            "🔴 ↓256K ↑64K"
        );
    }

    #[test]
    fn test_next_tray_title_hysteresis_avoids_idle_expansion_and_flapping() {
        // Stalled active download starting from dot-only does not expand to "↓0B"
        let (t1, z1) = next_tray_title(ShieldStatus::Unlocked, 0, 0, 1, false, 0);
        assert_eq!(t1, "⚪");
        assert_eq!(z1, 1);

        // Single 0 B/s dip from an active speed title holds "↓0B" for 1 tick
        let (t2, z2) = next_tray_title(ShieldStatus::Unlocked, 0, 0, 1, true, 0);
        assert_eq!(t2, "⚪ ↓0B");
        assert_eq!(z2, 1);

        // Second consecutive 0 B/s tick collapses cleanly to dot
        let (t3, z3) = next_tray_title(ShieldStatus::Unlocked, 0, 0, 1, true, z2);
        assert_eq!(t3, "⚪");
        assert_eq!(z3, 2);

        // Resuming transfer resets zero streak
        let (t4, z4) = next_tray_title(ShieldStatus::Unlocked, 512 * 1024, 0, 1, false, z3);
        assert_eq!(t4, "⚪ ↓512K");
        assert_eq!(z4, 0);
    }

    #[test]
    fn test_format_hud_labels() {
        assert_eq!(
            format_speed_hud_label(0, 0, 0, 0),
            "Transfers: Idle"
        );
        assert_eq!(
            format_speed_hud_label(1_500_000, 64 * 1024, 1, 0),
            "Transfers: ↓1.4 MB/s · ↑64 KB/s (1 down, 0 seed)"
        );
        assert_eq!(
            format_vpn_hud_label(ShieldStatus::LockedVerified, Some("utun4")),
            "🟢 VPN Shield Locked: utun4 (IP_BOUND_IF)"
        );
    }
}
