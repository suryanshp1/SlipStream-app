//! External Ecosystem Plane (PRD Section 4.2, FR-09, FR-11, FR-12):
//!
//! 1. **Instant IINA / VLC HTTP 206 Byte-Range Streamer + Watch & Purge** (`127.0.0.1:<port>`):
//!    - Protected by a per-session random 256-bit capability token (`/stream/{token}/{id}/{file_idx}/{filename}`)
//!      to prevent localhost SSRF/CSRF attacks.
//!    - Full RFC 9110 `Range: bytes=start-end` parsing, instant seek `SeekFrom::Start(start)` into
//!      `librqbit`'s priority-window `FileStream` (which blocks until highest-priority pieces & MP4
//!      tail `moov` atoms arrive), returning `206 Partial Content`.
//!    - One-click macOS player launcher (`iina://weblink?url=...`, `/Applications/IINA.app`,
//!      `/Applications/VLC.app`, or QuickTime / default media handler fallback) + Watch & Purge monitor
//!      that deletes ephemeral scratch data when playback finishes.
//! 2. **qBittorrent Web API v2 Compatibility Server** (`/api/v2/...`):
//!    - Drop-in compatibility for Sonarr, Radarr, and Prowlarr (`auth/login`, `app/version`,
//!      `app/webapiVersion`, `app/preferences`, `torrents/info`, `torrents/files`,
//!      `torrents/properties`, `torrents/add`, `torrents/pause`, `torrents/resume`, `torrents/delete`,
//!      `torrents/categories`, `torrents/createCategory`).
//! 3. **0600-Permissioned Unix Domain Socket IPC** (`~/Library/Application Support/com.slipstream.app/ipc.sock`):
//!    - Powers the `slipstream` CLI, Apple Shortcuts, and Raycast Extension with zero WebView wakeups.

use std::{
    io::SeekFrom,
    net::SocketAddr,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use anyhow::{bail, Result};
use axum::{
    body::Body,
    extract::{Form, Multipart, Path as AxumPath, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncSeekExt, AsyncWriteExt, BufReader},
    net::{TcpListener, UnixListener},
    process::Command,
};
use tokio_util::io::ReaderStream;
use tracing::{info, warn};

use crate::{
    daemon::{normalize_open_target, DaemonUiEvent, SlipstreamDaemon},
    engine::{AddRequest, TorrentEngine},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamLaunchResult {
    pub stream_url: String,
    pub launched_player: String,
    pub watch_and_purge: bool,
}

fn guess_media_mime(filename: &str) -> &'static str {
    let lower = filename.to_ascii_lowercase();
    if lower.ends_with(".mp4") || lower.ends_with(".m4v") {
        "video/mp4"
    } else if lower.ends_with(".mkv") {
        "video/x-matroska"
    } else if lower.ends_with(".webm") {
        "video/webm"
    } else if lower.ends_with(".mov") {
        "video/quicktime"
    } else if lower.ends_with(".avi") {
        "video/x-msvideo"
    } else if lower.ends_with(".mp3") {
        "audio/mpeg"
    } else if lower.ends_with(".flac") {
        "audio/flac"
    } else {
        "application/octet-stream"
    }
}

/// Parses an HTTP `Range: bytes=start-end` header against a file of `total_len` bytes.
pub fn parse_http_byte_range(range_hdr: &str, total_len: u64) -> Option<(u64, u64)> {
    if total_len == 0 {
        return None;
    }
    let spec = range_hdr.trim().strip_prefix("bytes=")?;
    let first_range = spec.split(',').next()?.trim();
    let (start_s, end_s) = first_range.split_once('-')?;

    if start_s.is_empty() {
        // Suffix range: bytes=-500 (final 500 bytes — critical for MP4 moov atom probe!)
        let suffix_len: u64 = end_s.parse().ok()?;
        if suffix_len == 0 {
            return None;
        }
        let start = total_len.saturating_sub(suffix_len);
        Some((start, total_len - 1))
    } else {
        let start: u64 = start_s.parse().ok()?;
        if start >= total_len {
            return None;
        }
        let end = if end_s.is_empty() {
            total_len - 1
        } else {
            end_s.parse::<u64>().ok()?.min(total_len - 1)
        };
        if end < start {
            return None;
        }
        Some((start, end))
    }
}

/// Starts the localhost HTTP server hosting both the authenticated HTTP 206 media streamer
/// and the opt-in qBittorrent v2 Web API on `127.0.0.1`.
pub async fn start_localhost_http_server(daemon: Arc<SlipstreamDaemon>, preferred_port: u16) -> Result<u16> {
    let bind_addr = SocketAddr::from(([127, 0, 0, 1], preferred_port));
    let listener = match TcpListener::bind(bind_addr).await {
        Ok(l) => l,
        Err(_) => TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).await?,
    };
    let actual_port = listener.local_addr()?.port();

    let app = Router::new()
        // Authenticated HTTP 206 Byte-Range Media Streamer
        .route(
            "/stream/{token}/{id}/{file_idx}/{filename}",
            get(handle_media_stream).head(handle_media_stream_head),
        )
        // qBittorrent Web API v2 endpoints for Sonarr / Radarr / Prowlarr
        .route("/api/v2/auth/login", post(qbit_auth_login))
        .route("/api/v2/app/version", get(qbit_app_version))
        .route("/api/v2/app/webapiVersion", get(qbit_webapi_version))
        .route("/api/v2/app/buildInfo", get(qbit_build_info))
        .route("/api/v2/app/preferences", get(qbit_preferences))
        .route("/api/v2/app/defaultSavePath", get(qbit_default_save_path))
        .route("/api/v2/torrents/info", get(qbit_torrents_info))
        .route("/api/v2/torrents/files", get(qbit_torrents_files))
        .route("/api/v2/torrents/properties", get(qbit_torrents_properties))
        .route("/api/v2/torrents/categories", get(qbit_categories))
        .route("/api/v2/torrents/createCategory", post(qbit_create_category))
        .route("/api/v2/torrents/add", post(qbit_torrents_add))
        .route("/api/v2/torrents/pause", post(qbit_torrents_pause))
        .route("/api/v2/torrents/stop", post(qbit_torrents_pause))
        .route("/api/v2/torrents/resume", post(qbit_torrents_resume))
        .route("/api/v2/torrents/start", post(qbit_torrents_resume))
        .route("/api/v2/torrents/delete", post(qbit_torrents_delete))
        .with_state(daemon);

    tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, app).await {
            warn!("Localhost HTTP server exited: {e}");
        }
    });

    info!(port = actual_port, "Started Slipstream localhost HTTP 206 streamer & qBittorrent v2 API");
    Ok(actual_port)
}

async fn handle_media_stream_head(
    State(daemon): State<Arc<SlipstreamDaemon>>,
    AxumPath((token, id, file_idx, filename)): AxumPath<(String, String, usize, String)>,
) -> Response {
    if token != daemon.stream_token() {
        return (StatusCode::FORBIDDEN, "Invalid capability token").into_response();
    }
    match daemon.engine().open_file_stream(&id, file_idx).await {
        Ok((_stream, total_len, _)) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, guess_media_mime(&filename))
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_LENGTH, total_len.to_string())
            .body(Body::empty())
            .unwrap(),
        Err(e) => (StatusCode::NOT_FOUND, e.to_string()).into_response(),
    }
}

async fn handle_media_stream(
    State(daemon): State<Arc<SlipstreamDaemon>>,
    AxumPath((token, id, file_idx, filename)): AxumPath<(String, String, usize, String)>,
    headers: HeaderMap,
) -> Response {
    if token != daemon.stream_token() {
        return (StatusCode::FORBIDDEN, "Invalid stream capability token").into_response();
    }

    let (mut stream, total_len, resolved_name) = match daemon.engine().open_file_stream(&id, file_idx).await {
        Ok(res) => res,
        Err(e) => return (StatusCode::SERVICE_UNAVAILABLE, e.to_string()).into_response(),
    };

    let mime = guess_media_mime(if filename.is_empty() {
        &resolved_name
    } else {
        &filename
    });

    if let Some(range_val) = headers.get(header::RANGE).and_then(|v| v.to_str().ok()) {
        if let Some((start, end)) = parse_http_byte_range(range_val, total_len) {
            if let Err(e) = stream.seek(SeekFrom::Start(start)).await {
                return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
            }
            let content_len = end - start + 1;
            let limited = stream.take(content_len);
            let body = Body::from_stream(ReaderStream::with_capacity(limited, 128 * 1024));
            return Response::builder()
                .status(StatusCode::PARTIAL_CONTENT)
                .header(header::CONTENT_TYPE, mime)
                .header(header::ACCEPT_RANGES, "bytes")
                .header(header::CONTENT_LENGTH, content_len.to_string())
                .header(
                    header::CONTENT_RANGE,
                    format!("bytes {}-{}/{}", start, end, total_len),
                )
                .body(body)
                .unwrap();
        } else {
            return Response::builder()
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{}", total_len))
                .body(Body::empty())
                .unwrap();
        }
    }

    let body = Body::from_stream(ReaderStream::with_capacity(stream, 128 * 1024));
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, total_len.to_string())
        .body(body)
        .unwrap()
}

/// Launches IINA or VLC on macOS pointing directly at Slipstream's authenticated HTTP 206 stream URL.
/// When `watch_and_purge` is true, monitors the player process and purges the ephemeral scratch
/// torrent automatically once the player closes (PRD FR-09).
pub async fn launch_external_media_player(
    daemon: Arc<SlipstreamDaemon>,
    id_or_hash: &str,
    file_index: Option<usize>,
    preferred_player: Option<&str>,
    watch_and_purge: bool,
) -> Result<StreamLaunchResult> {
    let detail = daemon.engine().inspect_torrent(id_or_hash).await?;
    let target_idx = file_index
        .or_else(|| {
            detail
                .files
                .iter()
                .filter(|f| f.is_streamable_media)
                .max_by_key(|f| f.length)
                .map(|f| f.index)
        })
        .unwrap_or(0);

    let file_entry = detail
        .files
        .iter()
        .find(|f| f.index == target_idx)
        .ok_or_else(|| anyhow::anyhow!("Torrent has no files to stream"))?;

    let safe_filename = PathBuf::from(&file_entry.path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("stream.mp4")
        .to_string();

    let stream_url = format!(
        "http://127.0.0.1:{}/stream/{}/{}/{}/{}",
        daemon.http_port(),
        daemon.stream_token(),
        detail.info_hash,
        target_idx,
        urlencoding::encode(&safe_filename)
    );

    let iina_bin = PathBuf::from("/Applications/IINA.app/Contents/MacOS/iina-cli");
    let iina_app = PathBuf::from("/Applications/IINA.app");
    let vlc_app = PathBuf::from("/Applications/VLC.app");

    let want_vlc = preferred_player
        .map(|p| p.eq_ignore_ascii_case("vlc"))
        .unwrap_or(false);

    let launched_player = if !want_vlc && iina_bin.exists() {
        Command::new(&iina_bin).arg(&stream_url).spawn()?;
        "IINA".to_string()
    } else if !want_vlc && iina_app.exists() {
        Command::new("/usr/bin/open")
            .args(["-a", "IINA", &stream_url])
            .spawn()?;
        "IINA".to_string()
    } else if vlc_app.exists() {
        Command::new("/usr/bin/open")
            .args(["-a", "VLC", &stream_url])
            .spawn()?;
        "VLC".to_string()
    } else {
        // Fallback to QuickTime Player / system default HTTP media stream handler
        let _ = Command::new("/usr/bin/open").arg(&stream_url).spawn();
        "macOS Default Player (Stream URL Ready)".to_string()
    };

    if watch_and_purge && (launched_player == "IINA" || launched_player == "VLC") {
        let proc_name = launched_player.clone();
        let hash_to_purge = detail.info_hash.clone();
        let daemon_cl = daemon.clone();
        tokio::spawn(async move {
            // Give player 8s to boot, then poll until player exits
            tokio::time::sleep(Duration::from_secs(8)).await;
            loop {
                tokio::time::sleep(Duration::from_secs(4)).await;
                let running = Command::new("/usr/bin/pgrep")
                    .args(["-x", &proc_name])
                    .output()
                    .await
                    .map(|o| o.status.success())
                    .unwrap_or(false);
                if !running {
                    info!(
                        info_hash = %hash_to_purge,
                        player = %proc_name,
                        "Watch & Purge: player closed, purging ephemeral scratch cache"
                    );
                    let _ = daemon_cl.engine().delete(&hash_to_purge, true).await;
                    break;
                }
            }
        });
    }

    Ok(StreamLaunchResult {
        stream_url,
        launched_player,
        watch_and_purge,
    })
}

// ============================================================================
// qBittorrent Web API v2 Compatibility Layer (Sonarr / Radarr / Prowlarr)
// ============================================================================

fn check_qbit_access(daemon: &SlipstreamDaemon, headers: &HeaderMap) -> Result<(), Response> {
    if !daemon.settings().qbit_api_enabled {
        return Err((
            StatusCode::FORBIDDEN,
            "qBittorrent v2 API is disabled in Slipstream Settings",
        )
            .into_response());
    }
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        let lower = origin.trim().to_ascii_lowercase();
        let allowed = lower.starts_with("http://127.0.0.1")
            || lower.starts_with("http://localhost")
            || lower.starts_with("http://[::1]");
        if !allowed {
            return Err((
                StatusCode::FORBIDDEN,
                "Cross-origin requests to qBittorrent v2 API are forbidden",
            )
                .into_response());
        }
    }
    Ok(())
}

async fn qbit_auth_login(
    State(daemon): State<Arc<SlipstreamDaemon>>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_qbit_access(&daemon, &headers) {
        return r;
    }
    Response::builder()
        .status(StatusCode::OK)
        .header(
            header::SET_COOKIE,
            format!("SID={}; HttpOnly; Path=/; SameSite=Lax", daemon.qbit_token()),
        )
        .body(Body::from("Ok."))
        .unwrap()
}

async fn qbit_app_version(
    State(daemon): State<Arc<SlipstreamDaemon>>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_qbit_access(&daemon, &headers) {
        return r;
    }
    "v5.0.0".into_response()
}

async fn qbit_webapi_version(
    State(daemon): State<Arc<SlipstreamDaemon>>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_qbit_access(&daemon, &headers) {
        return r;
    }
    "2.11.0".into_response()
}

async fn qbit_build_info(
    State(daemon): State<Arc<SlipstreamDaemon>>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_qbit_access(&daemon, &headers) {
        return r;
    }
    Json(serde_json::json!({
        "bitness": 64,
        "libtorrent": "2.0.11.0",
        "openssl": "3.4.0",
        "qt": "6.8.0",
        "zlib": "1.3.1",
        "slipstream": "1.0.0"
    }))
    .into_response()
}

async fn qbit_default_save_path(
    State(daemon): State<Arc<SlipstreamDaemon>>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_qbit_access(&daemon, &headers) {
        return r;
    }
    daemon.settings().download_dir.into_response()
}

async fn qbit_preferences(
    State(daemon): State<Arc<SlipstreamDaemon>>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_qbit_access(&daemon, &headers) {
        return r;
    }
    let s = daemon.settings();
    Json(serde_json::json!({
        "save_path": s.download_dir,
        "temp_path_enabled": false,
        "temp_path": "",
        "dht": s.enable_dht,
        "pex": true,
        "lsd": s.enable_lsd,
        "encryption": match s.encryption_mode {
            librqbit::EncryptionMode::Prefer => 0,
            librqbit::EncryptionMode::Require => 1,
            librqbit::EncryptionMode::Off => 2,
        },
        "listen_port": s.listen_port,
        "upnp": s.enable_upnp,
        "dl_limit": s.download_limit_kbps * 1024,
        "up_limit": s.upload_limit_kbps * 1024,
        "max_ratio_enabled": s.stop_seeding_on_complete || s.max_seed_ratio_enabled,
        "max_ratio": if s.stop_seeding_on_complete {
            0.0
        } else if s.max_seed_ratio_enabled {
            s.max_seed_ratio
        } else {
            -1.0
        },
        "max_seeding_time_enabled": false,
        "max_seeding_time": -1
    }))
    .into_response()
}

#[derive(Debug, Deserialize, Default)]
struct QbitInfoQuery {
    category: Option<String>,
    hashes: Option<String>,
}

async fn qbit_torrents_info(
    State(daemon): State<Arc<SlipstreamDaemon>>,
    headers: HeaderMap,
    Query(q): Query<QbitInfoQuery>,
) -> Response {
    if let Err(r) = check_qbit_access(&daemon, &headers) {
        return r;
    }
    let filter_hashes: Option<Vec<String>> = q.hashes.map(|h| {
        h.split('|')
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect()
    });

    let torrents = daemon.engine().list_torrents().await;
    let items: Vec<serde_json::Value> = torrents
        .into_iter()
        .filter(|t| {
            if let Some(ref cat) = q.category {
                if !cat.is_empty() && t.category.as_deref().unwrap_or("") != cat {
                    return false;
                }
            }
            if let Some(ref fh) = filter_hashes {
                if !fh.contains(&t.info_hash.to_ascii_lowercase()) {
                    return false;
                }
            }
            true
        })
        .map(|t| {
            let qbit_state = match t.state.as_str() {
                "downloading" => "downloading",
                "seeding" => "uploading",
                "paused" if t.finished => "pausedUP",
                "paused" => "pausedDL",
                "checking" => "checkingDL",
                _ => "error",
            };
            serde_json::json!({
                "hash": t.info_hash,
                "name": t.name,
                "size": t.total_bytes,
                "total_size": t.total_bytes,
                "progress": (t.progress_pct / 100.0).clamp(0.0, 1.0),
                "dlspeed": t.download_speed_bps,
                "upspeed": t.upload_speed_bps,
                "num_seeds": t.peers_live,
                "num_leechs": t.peers_connecting,
                "ratio": t.ratio,
                "eta": t.eta_secs.unwrap_or(8_640_000),
                "state": qbit_state,
                "category": t.category.unwrap_or_default(),
                "save_path": t.output_folder.clone(),
                "content_path": t.output_folder,
                "added_on": t.added_at_unix,
                "amount_left": t.total_bytes.saturating_sub(t.progress_bytes),
                "completed": t.progress_bytes,
                "uploaded": t.uploaded_bytes,
            })
        })
        .collect();

    Json(items).into_response()
}

#[derive(Debug, Deserialize)]
struct QbitHashQuery {
    hash: String,
}

async fn qbit_torrents_files(
    State(daemon): State<Arc<SlipstreamDaemon>>,
    headers: HeaderMap,
    Query(q): Query<QbitHashQuery>,
) -> Response {
    if let Err(r) = check_qbit_access(&daemon, &headers) {
        return r;
    }
    match daemon.engine().inspect_torrent(&q.hash).await {
        Ok(detail) => {
            let arr: Vec<serde_json::Value> = detail
                .files
                .into_iter()
                .map(|f| {
                    let prog = if f.length > 0 {
                        f.downloaded_bytes as f64 / f.length as f64
                    } else {
                        1.0
                    };
                    serde_json::json!({
                        "index": f.index,
                        "name": f.path,
                        "size": f.length,
                        "progress": prog,
                        "priority": if f.selected { 1 } else { 0 },
                        "is_seed": prog >= 1.0,
                    })
                })
                .collect();
            Json(arr).into_response()
        }
        Err(e) => (StatusCode::NOT_FOUND, e.to_string()).into_response(),
    }
}

async fn qbit_torrents_properties(
    State(daemon): State<Arc<SlipstreamDaemon>>,
    headers: HeaderMap,
    Query(q): Query<QbitHashQuery>,
) -> Response {
    if let Err(r) = check_qbit_access(&daemon, &headers) {
        return r;
    }
    let list = daemon.engine().list_torrents().await;
    if let Some(t) = list
        .into_iter()
        .find(|t| t.info_hash.eq_ignore_ascii_case(&q.hash))
    {
        Json(serde_json::json!({
            "save_path": t.output_folder,
            "addition_date": t.added_at_unix,
            "total_size": t.total_bytes,
            "total_uploaded": t.uploaded_bytes,
            "total_downloaded": t.progress_bytes,
            "dl_speed": t.download_speed_bps,
            "up_speed": t.upload_speed_bps,
            "share_ratio": t.ratio,
            "is_private": t.is_private,
        }))
        .into_response()
    } else {
        (StatusCode::NOT_FOUND, "Not found").into_response()
    }
}

async fn qbit_categories(
    State(daemon): State<Arc<SlipstreamDaemon>>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_qbit_access(&daemon, &headers) {
        return r;
    }
    let cats = daemon.categories();
    let mut obj = serde_json::Map::new();
    let default_dir = daemon.settings().download_dir;
    for (name, path) in cats {
        obj.insert(
            name.clone(),
            serde_json::json!({
                "name": name,
                "savePath": if path.is_empty() { default_dir.clone() } else { path }
            }),
        );
    }
    Json(serde_json::Value::Object(obj)).into_response()
}

#[derive(Debug, Deserialize)]
struct CreateCatForm {
    category: String,
    #[serde(rename = "savePath", default)]
    save_path: String,
}

async fn qbit_create_category(
    State(daemon): State<Arc<SlipstreamDaemon>>,
    headers: HeaderMap,
    Form(form): Form<CreateCatForm>,
) -> Response {
    if let Err(r) = check_qbit_access(&daemon, &headers) {
        return r;
    }
    daemon.upsert_category(form.category, form.save_path);
    (StatusCode::OK, "Ok.").into_response()
}

async fn qbit_torrents_add(
    State(daemon): State<Arc<SlipstreamDaemon>>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Response {
    if let Err(r) = check_qbit_access(&daemon, &headers) {
        return r;
    }
    let mut urls_text = String::new();
    let mut torrent_files: Vec<Vec<u8>> = Vec::new();
    let mut savepath: Option<String> = None;
    let mut category: Option<String> = None;
    let mut paused = false;
    let mut sequential = false;

    while let Ok(Some(field)) = multipart.next_field().await {
        let name = field.name().unwrap_or("").to_string();
        match name.as_str() {
            "urls" => {
                if let Ok(t) = field.text().await {
                    urls_text = t;
                }
            }
            "torrents" | "fileselect" => {
                if let Ok(b) = field.bytes().await {
                    if !b.is_empty() {
                        torrent_files.push(b.to_vec());
                    }
                }
            }
            "savepath" => {
                if let Ok(t) = field.text().await {
                    if !t.trim().is_empty() {
                        savepath = Some(t.trim().to_string());
                    }
                }
            }
            "category" => {
                if let Ok(t) = field.text().await {
                    if !t.trim().is_empty() {
                        category = Some(t.trim().to_string());
                    }
                }
            }
            "paused" | "stopped" => {
                if let Ok(t) = field.text().await {
                    paused = t.eq_ignore_ascii_case("true") || t == "1";
                }
            }
            "sequentialDownload" => {
                if let Ok(t) = field.text().await {
                    sequential = t.eq_ignore_ascii_case("true") || t == "1";
                }
            }
            _ => {}
        }
    }

    use base64::Engine;
    let mut added_any = false;

    for raw in torrent_files {
        let b64 = base64::engine::general_purpose::STANDARD.encode(raw);
        let res = daemon
            .engine()
            .add_torrent(AddRequest {
                source_url_or_magnet: None,
                torrent_bytes_b64: Some(b64),
                save_path: savepath.clone(),
                selected_files: None,
                sequential,
                paused,
                category: category.clone(),
                watch_and_purge: false,
            })
            .await;
        if res.is_ok() {
            added_any = true;
        }
    }

    for line in urls_text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let res = daemon
            .engine()
            .add_torrent(AddRequest {
                source_url_or_magnet: Some(line.to_string()),
                torrent_bytes_b64: None,
                save_path: savepath.clone(),
                selected_files: None,
                sequential,
                paused,
                category: category.clone(),
                watch_and_purge: false,
            })
            .await;
        if res.is_ok() {
            added_any = true;
        }
    }

    if added_any {
        (StatusCode::OK, "Ok.").into_response()
    } else {
        (StatusCode::BAD_REQUEST, "Fails.").into_response()
    }
}

#[derive(Debug, Deserialize)]
struct HashesForm {
    hashes: String,
    #[serde(rename = "deleteFiles", default)]
    delete_files: Option<String>,
}

async fn qbit_torrents_pause(
    State(daemon): State<Arc<SlipstreamDaemon>>,
    headers: HeaderMap,
    Form(form): Form<HashesForm>,
) -> Response {
    if let Err(r) = check_qbit_access(&daemon, &headers) {
        return r;
    }
    if form.hashes == "all" {
        let _ = daemon.engine().pause_all().await;
    } else {
        for h in form.hashes.split('|').filter(|s| !s.is_empty()) {
            let _ = daemon.engine().pause(h).await;
        }
    }
    (StatusCode::OK, "Ok.").into_response()
}

async fn qbit_torrents_resume(
    State(daemon): State<Arc<SlipstreamDaemon>>,
    headers: HeaderMap,
    Form(form): Form<HashesForm>,
) -> Response {
    if let Err(r) = check_qbit_access(&daemon, &headers) {
        return r;
    }
    if form.hashes == "all" {
        let _ = daemon.engine().resume_all().await;
    } else {
        for h in form.hashes.split('|').filter(|s| !s.is_empty()) {
            let _ = daemon.engine().resume(h).await;
        }
    }
    (StatusCode::OK, "Ok.").into_response()
}

async fn qbit_torrents_delete(
    State(daemon): State<Arc<SlipstreamDaemon>>,
    headers: HeaderMap,
    Form(form): Form<HashesForm>,
) -> Response {
    if let Err(r) = check_qbit_access(&daemon, &headers) {
        return r;
    }
    let del_files = form
        .delete_files
        .as_deref()
        .map(|v| v.eq_ignore_ascii_case("true") || v == "1")
        .unwrap_or(false);
    if form.hashes == "all" {
        let all = daemon.engine().list_torrents().await;
        for t in all {
            let _ = daemon.engine().delete(&t.info_hash, del_files).await;
        }
    } else {
        for h in form.hashes.split('|').filter(|s| !s.is_empty()) {
            let _ = daemon.engine().delete(h, del_files).await;
        }
    }
    (StatusCode::OK, "Ok.").into_response()
}

// ============================================================================
// 0600-Permissioned Unix Domain Socket IPC (CLI, Apple Shortcuts, Raycast)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum UnixSocketCommand {
    Status,
    List,
    Add {
        target: String,
        sequential: Option<bool>,
        watch_and_purge: Option<bool>,
        #[serde(default)]
        paused: Option<bool>,
        #[serde(default)]
        selected_files: Option<Vec<usize>>,
        #[serde(default)]
        save_path: Option<String>,
        #[serde(default)]
        category: Option<String>,
    },
    Preview {
        target: String,
        #[serde(default)]
        save_path: Option<String>,
    },
    Pause {
        target: String,
    },
    Resume {
        target: String,
    },
    PauseAll,
    ResumeAll,
    ToggleAltSpeed,
    VpnStatus,
    Stream {
        target: String,
        player: Option<String>,
    },
    Search {
        query: String,
        #[serde(default)]
        category: Option<crate::search::SearchCategory>,
        #[serde(default)]
        sort_by: Option<String>,
        #[serde(default)]
        min_seeders: Option<u32>,
        #[serde(default)]
        deep: Option<bool>,
    },
    FocusWindow,
    OpenInput {
        input: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnixSocketResponse {
    pub ok: bool,
    pub data: serde_json::Value,
    pub error: Option<String>,
}

pub fn default_ipc_socket_path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
    PathBuf::from(home)
        .join("Library")
        .join("Application Support")
        .join("com.slipstream.app")
        .join("ipc.sock")
}

/// Starts the `0600`-permissioned Unix domain socket server so `slipstream` CLI,
/// Raycast, and Apple Shortcuts interact directly with the headless Rust daemon.
pub fn start_unix_socket_server(daemon: Arc<SlipstreamDaemon>, sock_path: PathBuf) -> Result<()> {
    if let Some(parent) = sock_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if sock_path.exists() {
        let _ = std::fs::remove_file(&sock_path);
    }

    let listener = UnixListener::bind(&sock_path)?;
    // Enforce strict 0600 owner-only permissions per PRD Section 4.2
    std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600))?;
    info!(path = ?sock_path, "Bound 0600 Unix domain socket IPC server");

    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                continue;
            };
            let d = daemon.clone();
            tokio::spawn(async move {
                let (reader, mut writer) = stream.into_split();
                let mut lines = BufReader::new(reader).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let resp = match serde_json::from_str::<UnixSocketCommand>(&line) {
                        Ok(cmd) => dispatch_unix_command(&d, cmd).await,
                        Err(e) => UnixSocketResponse {
                            ok: false,
                            data: serde_json::Value::Null,
                            error: Some(format!("Invalid JSON command: {e}")),
                        },
                    };
                    if let Ok(mut encoded) = serde_json::to_vec(&resp) {
                        encoded.push(b'\n');
                        if writer.write_all(&encoded).await.is_err() {
                            break;
                        }
                    }
                }
            });
        }
    });

    Ok(())
}

async fn dispatch_unix_command(
    daemon: &Arc<SlipstreamDaemon>,
    cmd: UnixSocketCommand,
) -> UnixSocketResponse {
    let wrap = |res: Result<serde_json::Value>| match res {
        Ok(data) => UnixSocketResponse {
            ok: true,
            data,
            error: None,
        },
        Err(e) => UnixSocketResponse {
            ok: false,
            data: serde_json::Value::Null,
            error: Some(e.to_string()),
        },
    };

    match cmd {
        UnixSocketCommand::Status => {
            let snap = daemon.build_telemetry_snapshot(None).await;
            wrap(Ok(serde_json::to_value(snap).unwrap_or_default()))
        }
        UnixSocketCommand::List => {
            let list = daemon.engine().list_torrents().await;
            wrap(Ok(serde_json::to_value(list).unwrap_or_default()))
        }
        UnixSocketCommand::Add {
            target,
            sequential,
            watch_and_purge,
            paused,
            selected_files,
            save_path,
            category,
        } => {
            let res = daemon
                .engine()
                .add_torrent(AddRequest {
                    source_url_or_magnet: Some(target),
                    sequential: sequential.unwrap_or(false),
                    watch_and_purge: watch_and_purge.unwrap_or(false),
                    paused: paused.unwrap_or(false),
                    selected_files,
                    save_path,
                    category,
                    ..Default::default()
                })
                .await
                .map(|t| serde_json::to_value(t).unwrap_or_default());
            wrap(res)
        }
        UnixSocketCommand::Preview { target, save_path } => {
            let res = daemon
                .engine()
                .preview_intake(&AddRequest {
                    source_url_or_magnet: Some(target),
                    save_path,
                    ..Default::default()
                })
                .await
                .map(|p| serde_json::to_value(p).unwrap_or_default());
            wrap(res)
        }
        UnixSocketCommand::Pause { target } => {
            wrap(daemon.engine().pause(&target).await.map(|_| serde_json::json!({"paused": target})))
        }
        UnixSocketCommand::Resume { target } => {
            wrap(daemon.engine().resume(&target).await.map(|_| serde_json::json!({"resumed": target})))
        }
        UnixSocketCommand::PauseAll => {
            wrap(daemon.engine().pause_all().await.map(|_| serde_json::json!({"paused_all": true})))
        }
        UnixSocketCommand::ResumeAll => {
            wrap(daemon.engine().resume_all().await.map(|_| serde_json::json!({"resumed_all": true})))
        }
        UnixSocketCommand::ToggleAltSpeed => {
            let active = daemon.toggle_alt_speed().await;
            wrap(Ok(serde_json::json!({ "alt_speed_active": active })))
        }
        UnixSocketCommand::VpnStatus => {
            let diag = daemon.run_vpn_diagnostics().await;
            wrap(Ok(serde_json::to_value(diag).unwrap_or_default()))
        }
        UnixSocketCommand::Stream { target, player } => {
            let res = launch_external_media_player(
                daemon.clone(),
                &target,
                None,
                player.as_deref(),
                false,
            )
            .await
            .map(|r| serde_json::to_value(r).unwrap_or_default());
            wrap(res)
        }
        UnixSocketCommand::Search {
            query,
            category,
            sort_by,
            min_seeders,
            deep,
        } => {
            let res = daemon
                .search_structured(crate::search::SearchQueryRequest {
                    query,
                    category: category.unwrap_or_default(),
                    sort_by,
                    min_seeders,
                    deep: deep.unwrap_or(false),
                    ..Default::default()
                })
                .await
                .map(|r| serde_json::to_value(r).unwrap_or_default());
            wrap(res)
        }
        UnixSocketCommand::FocusWindow => {
            daemon.emit_ui_event(DaemonUiEvent::FocusWindow);
            wrap(Ok(serde_json::json!({ "focused": true })))
        }
        UnixSocketCommand::OpenInput { input } => {
            if let Some(target) = normalize_open_target(&input) {
                daemon.emit_ui_event(DaemonUiEvent::OpenInput(target.clone()));
                wrap(Ok(serde_json::json!({ "queued": target })))
            } else {
                wrap(Err(anyhow::anyhow!("Unsupported magnet or torrent input")))
            }
        }
    }
}

/// Client helper used by the `slipstream` CLI binary to send a single JSON command over `ipc.sock`.
pub async fn send_unix_socket_command(
    sock_path: &PathBuf,
    cmd: &UnixSocketCommand,
) -> Result<UnixSocketResponse> {
    let stream = tokio::net::UnixStream::connect(sock_path).await.map_err(|e| {
        anyhow::anyhow!(
            "Could not connect to Slipstream daemon socket at {:?} ({}). Is Slipstream running?",
            sock_path,
            e
        )
    })?;
    let (reader, mut writer) = stream.into_split();
    let mut payload = serde_json::to_vec(cmd)?;
    payload.push(b'\n');
    writer.write_all(&payload).await?;

    let mut lines = BufReader::new(reader).lines();
    let Some(line) = lines.next_line().await? else {
        bail!("Daemon closed Unix socket without replying");
    };
    let resp: UnixSocketResponse = serde_json::from_str(&line)?;
    Ok(resp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_http_206_range_parser_including_mp4_moov_suffix() {
        // Standard byte range
        assert_eq!(
            parse_http_byte_range("bytes=0-1023", 10_000),
            Some((0, 1023))
        );
        // Open-ended range
        assert_eq!(
            parse_http_byte_range("bytes=5000-", 10_000),
            Some((5000, 9999))
        );
        // Suffix range for MP4 moov tail probing
        assert_eq!(
            parse_http_byte_range("bytes=-500", 10_000),
            Some((9500, 9999))
        );
        // Out of bounds rejected cleanly -> 416 Range Not Satisfiable
        assert_eq!(parse_http_byte_range("bytes=10000-10500", 10_000), None);
    }

    #[test]
    fn test_unix_socket_command_legacy_and_extended_deserialization() {
        // Legacy Add payload without new optional fields must remain compatible
        let legacy_add: UnixSocketCommand = serde_json::from_str(
            r#"{"cmd":"add","target":"magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567","sequential":true,"watch_and_purge":false}"#,
        )
        .expect("legacy add command should deserialize");
        match legacy_add {
            UnixSocketCommand::Add {
                target,
                sequential,
                watch_and_purge,
                paused,
                selected_files,
                save_path,
                category,
            } => {
                assert!(target.starts_with("magnet:?"));
                assert_eq!(sequential, Some(true));
                assert_eq!(watch_and_purge, Some(false));
                assert_eq!(paused, None);
                assert_eq!(selected_files, None);
                assert_eq!(save_path, None);
                assert_eq!(category, None);
            }
            other => panic!("expected Add, got {other:?}"),
        }

        // Legacy Search payload without sort_by / min_seeders / deep
        let legacy_search: UnixSocketCommand = serde_json::from_str(
            r#"{"cmd":"search","query":"ubuntu 24.04","category":"software"}"#,
        )
        .expect("legacy search command should deserialize");
        match legacy_search {
            UnixSocketCommand::Search {
                query,
                category,
                sort_by,
                min_seeders,
                deep,
            } => {
                assert_eq!(query, "ubuntu 24.04");
                assert_eq!(category, Some(crate::search::SearchCategory::Software));
                assert_eq!(sort_by, None);
                assert_eq!(min_seeders, None);
                assert_eq!(deep, None);
            }
            other => panic!("expected Search, got {other:?}"),
        }

        // New Preview command round-trip
        let preview_cmd = UnixSocketCommand::Preview {
            target: "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567".to_string(),
            save_path: Some("/tmp/downloads".to_string()),
        };
        let encoded = serde_json::to_string(&preview_cmd).unwrap();
        let decoded: UnixSocketCommand = serde_json::from_str(&encoded).unwrap();
        assert!(matches!(decoded, UnixSocketCommand::Preview { .. }));
    }
}
