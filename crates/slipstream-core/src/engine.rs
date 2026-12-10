//! Core Transfer Engine Trait & Vendored `librqbit` Implementation (PRD Section 4.1 & 6.2).
//!
//! - Isolates BitTorrent protocol operations behind the `TorrentEngine` async Rust trait.
//! - Uses deterministic BEP-20 Azureus-style Peer ID prefix `-SL1000-` and semantic User-Agent
//!   `Slipstream/1.0.0` (never spoofing other clients per PRD Section 6.2).
//! - Supports dynamic hot-rebinding across VPN `utun` interface shifts: cleanly stops active sockets,
//!   persists fastresume state, and recreates the bound `librqbit::Session` on the new `IP_BOUND_IF`
//!   device without losing piece progress.

use std::{
    collections::HashMap,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6},
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use anyhow::{anyhow, bail, Context, Result};
use async_trait::async_trait;
use bytes::Bytes;
use librqbit::{
    api::TorrentIdOrHash,
    limits::LimitsConfig,
    AddTorrent, AddTorrentOptions, AddTorrentResponse, ConnectionOptions, DhtSessionConfig,
    EncryptionMode, ListenerMode, ListenerOptions, ManagedTorrent, PeerConnectionOptions, Session,
    SessionOptions, SessionPersistenceConfig, TorrentStatsState,
};
use librqbit_core::hash_id::Id20;
use parking_lot::RwLock;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncSeek};
use tracing::{info, warn};

use crate::security::{inspect_torrent_file_tree, MalwareScanReport};

/// Deterministic BEP-20 Peer ID prefix for Slipstream v1.0.0 (`-SL1000-` + 12 random alphanumeric bytes).
pub fn generate_slipstream_peer_id() -> Id20 {
    const PREFIX: &[u8; 8] = b"-SL1000-";
    const CHARSET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut id = [0u8; 20];
    id[..8].copy_from_slice(PREFIX);
    let mut rnd = [0u8; 12];
    rand::rng().fill_bytes(&mut rnd);
    for i in 0..12 {
        id[8 + i] = CHARSET[(rnd[i] as usize) % CHARSET.len()];
    }
    Id20::new(id)
}

pub trait AsyncSeekableStream: AsyncRead + AsyncSeek + Unpin + Send {}
impl<T: AsyncRead + AsyncSeek + Unpin + Send> AsyncSeekableStream for T {}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineConfig {
    pub download_dir: PathBuf,
    pub persistence_dir: PathBuf,
    pub bind_interface: Option<String>,
    pub listen_port: u16,
    pub enable_dht: bool,
    pub enable_lsd: bool,
    pub enable_upnp: bool,
    pub ipv4_only: bool,
    pub socks5_proxy_url: Option<String>,
    pub encryption_mode: EncryptionMode,
    pub download_limit_bps: Option<u32>,
    pub upload_limit_bps: Option<u32>,
    pub blocklist_url: Option<String>,
    pub peer_limit: usize,
}

impl EngineConfig {
    pub fn default_for_paths(download_dir: PathBuf, persistence_dir: PathBuf) -> Self {
        Self {
            download_dir,
            persistence_dir,
            bind_interface: None,
            listen_port: 51413,
            enable_dht: true,
            enable_lsd: true,
            enable_upnp: true,
            ipv4_only: false,
            socks5_proxy_url: None,
            encryption_mode: EncryptionMode::Prefer,
            download_limit_bps: None,
            upload_limit_bps: None,
            blocklist_url: None,
            peer_limit: 128,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TorrentFileSummary {
    pub index: usize,
    pub path: String,
    pub length: u64,
    pub downloaded_bytes: u64,
    pub selected: bool,
    pub is_streamable_media: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeerSummary {
    pub addr: String,
    pub state: String,
    pub downloaded_bytes: u64,
    pub uploaded_bytes: u64,
    pub errors: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TorrentSummary {
    pub id: usize,
    pub info_hash: String,
    pub name: String,
    pub state: String,
    pub is_private: bool,
    pub is_sequential: bool,
    pub progress_bytes: u64,
    pub total_bytes: u64,
    pub uploaded_bytes: u64,
    pub progress_pct: f64,
    pub ratio: f64,
    pub download_speed_bps: u64,
    pub upload_speed_bps: u64,
    pub eta_secs: Option<u64>,
    pub peers_live: usize,
    pub peers_connecting: usize,
    pub peers_seen: usize,
    pub output_folder: String,
    pub finished: bool,
    pub error: Option<String>,
    pub category: Option<String>,
    pub watch_and_purge: bool,
    pub added_at_unix: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TorrentInspectorDetail {
    pub id: usize,
    pub info_hash: String,
    pub name: String,
    pub is_private: bool,
    pub is_sequential: bool,
    pub piece_count: u32,
    pub piece_have_bitmap: Vec<u8>,
    pub trackers: Vec<String>,
    pub files: Vec<TorrentFileSummary>,
    pub peers: Vec<PeerSummary>,
    pub malware_report: MalwareScanReport,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IntakePreview {
    pub info_hash: String,
    pub name: String,
    pub total_bytes: u64,
    pub is_private: bool,
    pub trackers: Vec<String>,
    pub destination_folder: String,
    pub destination_free_bytes: u64,
    pub malware_report: MalwareScanReport,
    pub primary_media_file_index: Option<usize>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AddRequest {
    pub source_url_or_magnet: Option<String>,
    pub torrent_bytes_b64: Option<String>,
    pub save_path: Option<String>,
    pub selected_files: Option<Vec<usize>>,
    pub sequential: bool,
    pub paused: bool,
    pub category: Option<String>,
    pub watch_and_purge: bool,
}

#[async_trait]
pub trait TorrentEngine: Send + Sync {
    async fn preview_intake(&self, req: &AddRequest) -> Result<IntakePreview>;
    async fn add_torrent(&self, req: AddRequest) -> Result<TorrentSummary>;
    async fn list_torrents(&self) -> Vec<TorrentSummary>;
    async fn inspect_torrent(&self, id_or_hash: &str) -> Result<TorrentInspectorDetail>;
    async fn pause(&self, id_or_hash: &str) -> Result<()>;
    async fn resume(&self, id_or_hash: &str) -> Result<()>;
    async fn pause_all(&self) -> Result<()>;
    async fn resume_all(&self) -> Result<()>;
    async fn delete(&self, id_or_hash: &str, delete_files: bool) -> Result<()>;
    async fn set_sequential(&self, id_or_hash: &str, sequential: bool) -> Result<()>;
    async fn update_selected_files(&self, id_or_hash: &str, files: Vec<usize>) -> Result<()>;
    async fn update_rate_limits(&self, down_bps: Option<u32>, up_bps: Option<u32>);
    async fn open_file_stream(
        &self,
        id_or_hash: &str,
        file_index: usize,
    ) -> Result<(Box<dyn AsyncSeekableStream>, u64, String)>;
    async fn halt_network_immediately(&self);
    async fn rebind_session(&self, new_cfg: EngineConfig) -> Result<()>;
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ExtraTorrentMeta {
    category: Option<String>,
    watch_and_purge: bool,
    added_at_unix: i64,
    quarantine_stamped: bool,
}

pub struct LibrqbitEngine {
    session: tokio::sync::RwLock<Option<Arc<Session>>>,
    config: RwLock<EngineConfig>,
    extra_meta: RwLock<HashMap<String, ExtraTorrentMeta>>,
}

pub struct FinishedTorrentInfo {
    pub name: String,
    pub info_hash: String,
    pub output_folder: PathBuf,
    pub file_paths: Vec<PathBuf>,
}

impl LibrqbitEngine {
    pub async fn start(config: EngineConfig) -> Result<Arc<Self>> {
        std::fs::create_dir_all(&config.download_dir)?;
        std::fs::create_dir_all(&config.persistence_dir)?;
        let _ = librqbit::try_increase_nofile_limit();

        let session = Self::build_session(&config).await?;
        Ok(Arc::new(Self {
            session: tokio::sync::RwLock::new(Some(session)),
            config: RwLock::new(config),
            extra_meta: RwLock::new(HashMap::new()),
        }))
    }

    /// Starts in Fail-Closed halted state (no live BitTorrent sockets) when VPN Sentinel
    /// detects that the required tunnel is currently offline at boot.
    pub fn start_halted(config: EngineConfig) -> Result<Arc<Self>> {
        std::fs::create_dir_all(&config.download_dir)?;
        std::fs::create_dir_all(&config.persistence_dir)?;
        Ok(Arc::new(Self {
            session: tokio::sync::RwLock::new(None),
            config: RwLock::new(config),
            extra_meta: RwLock::new(HashMap::new()),
        }))
    }

    async fn build_session(cfg: &EngineConfig) -> Result<Arc<Session>> {
        let make_opts = |port: u16| -> SessionOptions {
            let listen_addr = if cfg.ipv4_only {
                SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port))
            } else {
                SocketAddr::V6(SocketAddrV6::new(Ipv6Addr::UNSPECIFIED, port, 0, 0))
            };

            let dht = if cfg.enable_dht && cfg.socks5_proxy_url.is_none() {
                Some(DhtSessionConfig::default())
            } else {
                None
            };

            SessionOptions {
                dht,
                bind_device_name: cfg.bind_interface.clone(),
                fastresume: true,
                persistence: Some(SessionPersistenceConfig::Json {
                    folder: Some(cfg.persistence_dir.clone()),
                }),
                peer_id: Some(generate_slipstream_peer_id()),
                listen: Some(ListenerOptions {
                    mode: ListenerMode::TcpAndUtp,
                    listen_addr,
                    enable_upnp_port_forwarding: cfg.enable_upnp,
                    ..Default::default()
                }),
                connect: Some(ConnectionOptions {
                    proxy_url: cfg.socks5_proxy_url.clone().filter(|s| !s.trim().is_empty()),
                    enable_tcp: true,
                    peer_opts: Some(PeerConnectionOptions {
                        connect_timeout: Some(Duration::from_secs(8)),
                        read_write_timeout: Some(Duration::from_secs(60)),
                        keep_alive_interval: Some(Duration::from_secs(30)),
                        max_request_window: Some(256),
                    }),
                    encryption_mode: cfg.encryption_mode,
                }),
                ratelimits: LimitsConfig {
                    download_bps: cfg.download_limit_bps.and_then(NonZeroU32::new),
                    upload_bps: cfg.upload_limit_bps.and_then(NonZeroU32::new),
                },
                blocklist_url: cfg.blocklist_url.clone().filter(|s| !s.trim().is_empty()),
                peer_limit: Some(cfg.peer_limit),
                disable_local_service_discovery: !cfg.enable_lsd || cfg.bind_interface.is_some(),
                ipv4_only: cfg.ipv4_only,
                client_name_and_version: Some("Slipstream/1.0.0".to_string()),
                ..Default::default()
            }
        };

        info!(
            bind_interface = ?cfg.bind_interface,
            port = cfg.listen_port,
            encryption = ?cfg.encryption_mode,
            "Starting Slipstream BitTorrent session"
        );
        match Session::new_with_opts(cfg.download_dir.clone(), make_opts(cfg.listen_port)).await {
            Ok(s) => Ok(s),
            Err(first_err) => {
                // Fallback to OS-assigned ephemeral port if 51413 is busy
                warn!(
                    "Primary port {} unavailable ({first_err:#}), retrying with ephemeral listen port",
                    cfg.listen_port
                );
                Session::new_with_opts(cfg.download_dir.clone(), make_opts(0)).await
            }
        }
    }

    fn resolve_handle(session: &Session, id_or_hash: &str) -> Result<Arc<ManagedTorrent>> {
        let parsed = TorrentIdOrHash::parse(id_or_hash)
            .or_else(|_| id_or_hash.parse::<usize>().map(TorrentIdOrHash::Id))
            .map_err(|_| anyhow!("Invalid torrent identifier '{}'", id_or_hash))?;
        session
            .get(parsed)
            .ok_or_else(|| anyhow!("Torrent '{}' not found", id_or_hash))
    }

    fn decode_add_source(req: &AddRequest) -> Result<AddTorrent<'static>> {
        if let Some(ref b64) = req.torrent_bytes_b64 {
            use base64::Engine;
            let raw = base64::engine::general_purpose::STANDARD
                .decode(b64.trim())
                .context("Invalid base64 .torrent payload")?;
            return Ok(AddTorrent::from_bytes(Bytes::from(raw)));
        }
        if let Some(ref src) = req.source_url_or_magnet {
            let trimmed = src.trim();
            if trimmed.is_empty() {
                bail!("Empty magnet or torrent URL");
            }
            if Path::new(trimmed).exists() && trimmed.ends_with(".torrent") {
                let raw = std::fs::read(trimmed)?;
                return Ok(AddTorrent::from_bytes(Bytes::from(raw)));
            }
            return Ok(AddTorrent::from_url(trimmed.to_string()));
        }
        bail!("Either source_url_or_magnet or torrent_bytes_b64 is required")
    }

    fn summarize_handle(&self, id: usize, handle: &Arc<ManagedTorrent>) -> TorrentSummary {
        let stats = handle.summary_stats();
        let info_hash = hex::encode(handle.info_hash().0);
        let name = handle
            .name()
            .unwrap_or_else(|| format!(" magnet:{}", &info_hash[..12]));
        let is_private = handle
            .with_metadata(|m| m.info.info().private)
            .unwrap_or(false);
        let is_sequential = handle.shared().is_sequential();

        let state_str = match stats.state {
            TorrentStatsState::Initializing { .. } => "checking",
            TorrentStatsState::Live => {
                if stats.finished {
                    "seeding"
                } else {
                    "downloading"
                }
            }
            TorrentStatsState::Paused => "paused",
            TorrentStatsState::Error => "error",
        }
        .to_string();

        let (down_bps, up_bps, eta_secs, peers_live, peers_conn, peers_seen) =
            if let Some(ref live) = stats.live {
                let ps = &live.snapshot.peer_stats;
                let eta = if stats.finished {
                    Some(0)
                } else {
                    let rem = stats.total_bytes.saturating_sub(stats.progress_bytes);
                    let bps = live.download_speed.as_bytes();
                    if bps > 0 {
                        Some(rem / bps)
                    } else {
                        None
                    }
                };
                (
                    live.download_speed.as_bytes(),
                    live.upload_speed.as_bytes(),
                    eta,
                    ps.live as usize,
                    ps.connecting as usize,
                    ps.seen as usize,
                )
            } else {
                let eta = if stats.finished { Some(0) } else { None };
                (0, 0, eta, 0, 0, 0)
            };

        let pct = if stats.total_bytes > 0 {
            ((stats.progress_bytes as f64 / stats.total_bytes as f64) * 1000.0).round() / 10.0
        } else {
            0.0
        };
        let ratio = if stats.progress_bytes > 0 {
            ((stats.uploaded_bytes as f64 / stats.progress_bytes as f64) * 100.0).round() / 100.0
        } else {
            0.0
        };

        let meta_map = self.extra_meta.read();
        let extra = meta_map.get(&info_hash);

        TorrentSummary {
            id,
            info_hash: info_hash.clone(),
            name,
            state: state_str,
            is_private,
            is_sequential,
            progress_bytes: stats.progress_bytes,
            total_bytes: stats.total_bytes,
            uploaded_bytes: stats.uploaded_bytes,
            progress_pct: pct,
            ratio,
            download_speed_bps: down_bps,
            upload_speed_bps: up_bps,
            eta_secs,
            peers_live,
            peers_connecting: peers_conn,
            peers_seen,
            output_folder: handle.output_folder().to_string_lossy().into_owned(),
            finished: stats.finished,
            error: stats.error,
            category: extra.and_then(|e| e.category.clone()),
            watch_and_purge: extra.map(|e| e.watch_and_purge).unwrap_or(false),
            added_at_unix: extra
                .map(|e| e.added_at_unix)
                .filter(|t| *t > 0)
                .unwrap_or_else(|| chrono::Utc::now().timestamp()),
        }
    }

    pub fn config_snapshot(&self) -> EngineConfig {
        self.config.read().clone()
    }

    /// Checks newly finished downloads to stamp `com.apple.quarantine` and fire optional post-download hooks.
    pub fn drain_newly_finished_for_quarantine(&self) -> Vec<FinishedTorrentInfo> {
        let mut newly_done = Vec::new();
        let Ok(guard) = self.session.try_read() else {
            return newly_done;
        };
        let Some(ref session) = *guard else {
            return newly_done;
        };

        let list: Vec<(usize, Arc<ManagedTorrent>)> = session.with_torrents(|it| {
            it.map(|(id, h)| (id, h.clone())).collect()
        });

        let mut meta = self.extra_meta.write();
        for (_id, h) in list {
            let st = h.stats();
            if st.finished && st.total_bytes > 0 {
                let hash = hex::encode(h.info_hash().0);
                let entry = meta.entry(hash.clone()).or_default();
                if !entry.quarantine_stamped {
                    entry.quarantine_stamped = true;
                    let name = h.name().unwrap_or_else(|| hash.clone());
                    let out_folder = h.output_folder().to_path_buf();
                    let only_files = h.only_files();
                    let file_paths = h
                        .with_metadata(|m| {
                            m.file_infos
                                .iter()
                                .enumerate()
                                .filter(|(idx, _)| {
                                    only_files
                                        .as_ref()
                                        .map(|sel| sel.contains(idx))
                                        .unwrap_or(true)
                                })
                                .map(|(_, fi)| out_folder.join(&fi.relative_filename))
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    newly_done.push(FinishedTorrentInfo {
                        name,
                        info_hash: hash,
                        output_folder: out_folder,
                        file_paths,
                    });
                }
            }
        }
        newly_done
    }
}

fn is_streamable_filename(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [
        ".mkv", ".mp4", ".m4v", ".mov", ".webm", ".avi", ".ts", ".mp3", ".flac", ".m4a",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
}

#[async_trait]
impl TorrentEngine for LibrqbitEngine {
    async fn preview_intake(&self, req: &AddRequest) -> Result<IntakePreview> {
        let session_opt = self.session.read().await.clone();
        let session = session_opt.ok_or_else(|| {
            anyhow!("VPN Kill-Switch is active — connect VPN before resolving torrents")
        })?;

        let add = Self::decode_add_source(req)?;
        let dest = req
            .save_path
            .clone()
            .unwrap_or_else(|| self.config.read().download_dir.to_string_lossy().into_owned());

        let resp = session
            .add_torrent(
                add,
                Some(AddTorrentOptions {
                    list_only: true,
                    output_folder: Some(dest.clone()),
                    ..Default::default()
                }),
            )
            .await?;

        match resp {
            AddTorrentResponse::ListOnly(lo) => {
                let info_hash = hex::encode(lo.info_hash.0);
                let name = lo
                    .info
                    .name()
                    .map(|n| n.into_owned())
                    .unwrap_or_else(|| info_hash.clone());
                let is_private = lo.info.info().private;
                let mut files_raw = Vec::new();
                let mut total_bytes = 0u64;
                let mut best_media: Option<(usize, u64)> = None;

                for (idx, fd) in lo.info.iter_file_details().enumerate() {
                    let rel = fd.filename.to_string();
                    total_bytes += fd.len;
                    if is_streamable_filename(&rel) {
                        if best_media.map(|(_, l)| fd.len > l).unwrap_or(true) {
                            best_media = Some((idx, fd.len));
                        }
                    }
                    files_raw.push((rel, fd.len));
                }

                let malware_report = inspect_torrent_file_tree(&files_raw);
                let (_, free_bytes) =
                    crate::power::query_volume_space(Path::new(&dest)).unwrap_or((0, 0));

                Ok(IntakePreview {
                    info_hash,
                    name,
                    total_bytes,
                    is_private,
                    trackers: Vec::new(),
                    destination_folder: dest,
                    destination_free_bytes: free_bytes,
                    malware_report,
                    primary_media_file_index: best_media.map(|(i, _)| i),
                })
            }
            AddTorrentResponse::AlreadyManaged(id, handle) => {
                let summary = self.summarize_handle(id, &handle);
                let detail = self.inspect_torrent(&id.to_string()).await?;
                let (_, free_bytes) =
                    crate::power::query_volume_space(Path::new(&summary.output_folder))
                        .unwrap_or((0, 0));
                let best_media = detail
                    .files
                    .iter()
                    .filter(|f| f.is_streamable_media)
                    .max_by_key(|f| f.length)
                    .map(|f| f.index);
                Ok(IntakePreview {
                    info_hash: summary.info_hash,
                    name: summary.name,
                    total_bytes: summary.total_bytes,
                    is_private: summary.is_private,
                    trackers: detail.trackers,
                    destination_folder: summary.output_folder,
                    destination_free_bytes: free_bytes,
                    malware_report: detail.malware_report,
                    primary_media_file_index: best_media,
                })
            }
            AddTorrentResponse::Added(id, handle) => {
                bail!("Unexpected immediate add for preview on torrent #{id}: {:?}", handle.name())
            }
        }
    }

    async fn add_torrent(&self, mut req: AddRequest) -> Result<TorrentSummary> {
        let session_opt = self.session.read().await.clone();
        let session = session_opt.ok_or_else(|| {
            anyhow!("VPN Kill-Switch is active — connect VPN before starting transfers")
        })?;

        // If caller didn't explicitly choose files and we have raw .torrent bytes, run Malware Shield
        // pre-flight automatically so mixed-media droppers are unchecked by default (FR-08)!
        if req.selected_files.is_none() && req.torrent_bytes_b64.is_some() {
            if let Ok(preview) = self.preview_intake(&req).await {
                if preview.malware_report.flagged_count > 0
                    && !preview.malware_report.safe_file_indices.is_empty()
                {
                    req.selected_files = Some(preview.malware_report.safe_file_indices);
                }
            }
        }

        let dest = if req.watch_and_purge {
            let scratch = self.config.read().persistence_dir.join("ephemeral_scratch");
            std::fs::create_dir_all(&scratch)?;
            Some(scratch.to_string_lossy().into_owned())
        } else {
            req.save_path.clone().filter(|s| !s.trim().is_empty())
        };

        let add = Self::decode_add_source(&req)?;
        let resp = session
            .add_torrent(
                add,
                Some(AddTorrentOptions {
                    paused: req.paused,
                    only_files: req.selected_files.clone(),
                    overwrite: true,
                    output_folder: dest,
                    sequential: req.sequential || req.watch_and_purge,
                    ..Default::default()
                }),
            )
            .await?;

        let (id, handle) = match resp {
            AddTorrentResponse::Added(id, h) | AddTorrentResponse::AlreadyManaged(id, h) => (id, h),
            AddTorrentResponse::ListOnly(_) => bail!("Unexpected list_only response"),
        };

        // Post-resolution Malware Shield enforcement for magnet links as well:
        if req.selected_files.is_none() {
            if let Ok(files_raw) = handle.with_metadata(|m| {
                m.file_infos
                    .iter()
                    .map(|fi| (fi.relative_filename.to_string_lossy().into_owned(), fi.len))
                    .collect::<Vec<_>>()
            }) {
                let report = inspect_torrent_file_tree(&files_raw);
                if report.severity == crate::security::ThreatSeverity::HighRisk
                    && !report.safe_file_indices.is_empty()
                {
                    let safe_set: std::collections::HashSet<usize> =
                        report.safe_file_indices.into_iter().collect();
                    let _ = session.update_only_files(&handle, &safe_set).await;
                }
            }
        }

        let hash_hex = hex::encode(handle.info_hash().0);
        self.extra_meta.write().insert(
            hash_hex,
            ExtraTorrentMeta {
                category: req.category,
                watch_and_purge: req.watch_and_purge,
                added_at_unix: chrono::Utc::now().timestamp(),
                quarantine_stamped: false,
            },
        );

        Ok(self.summarize_handle(id, &handle))
    }

    async fn list_torrents(&self) -> Vec<TorrentSummary> {
        let guard = self.session.read().await;
        let Some(ref session) = *guard else {
            return Vec::new();
        };
        let mut out = session.with_torrents(|it| {
            it.map(|(id, h)| self.summarize_handle(id, h))
                .collect::<Vec<_>>()
        });
        out.sort_by(|a, b| b.id.cmp(&a.id));
        out
    }

    async fn inspect_torrent(&self, id_or_hash: &str) -> Result<TorrentInspectorDetail> {
        let guard = self.session.read().await;
        let session = guard
            .as_ref()
            .ok_or_else(|| anyhow!("Session currently halted by VPN Sentinel"))?;
        let handle = Self::resolve_handle(session, id_or_hash)?;
        let stats = handle.stats();
        let info_hash = hex::encode(handle.info_hash().0);
        let name = handle.name().unwrap_or_else(|| info_hash.clone());
        let is_private = handle
            .with_metadata(|m| m.info.info().private)
            .unwrap_or(false);
        let only_files = handle.only_files();

        let files_raw: Vec<(String, u64)> = handle
            .with_metadata(|m| {
                m.file_infos
                    .iter()
                    .map(|fi| (fi.relative_filename.to_string_lossy().into_owned(), fi.len))
                    .collect()
            })
            .unwrap_or_default();

        let malware_report = inspect_torrent_file_tree(&files_raw);
        let files: Vec<TorrentFileSummary> = files_raw
            .into_iter()
            .enumerate()
            .map(|(idx, (path, length))| {
                let selected = only_files
                    .as_ref()
                    .map(|list| list.contains(&idx))
                    .unwrap_or(true);
                let downloaded_bytes = stats.file_progress.get(idx).copied().unwrap_or(0);
                let is_streamable_media = is_streamable_filename(&path);
                TorrentFileSummary {
                    index: idx,
                    path,
                    length,
                    downloaded_bytes,
                    selected,
                    is_streamable_media,
                }
            })
            .collect();

        let trackers: Vec<String> = handle
            .shared()
            .trackers
            .iter()
            .map(|u| u.to_string())
            .collect();

        let api = librqbit::Api::new(session.clone(), None);
        let (piece_count, piece_have_bitmap) = match api.api_dump_haves(TorrentIdOrHash::Id(handle.id())) {
            Ok((bf, total)) => {
                // Sample down to at most 256 UI cells for fast 4Hz rendering
                let total_usize = total as usize;
                let cells = total_usize.min(256).max(1);
                let mut bar = Vec::with_capacity(cells);
                for c in 0..cells {
                    let start = (c * total_usize) / cells;
                    let end = (((c + 1) * total_usize) / cells).max(start + 1).min(total_usize);
                    let have_cnt = (start..end)
                        .filter(|&i| bf.get(i).map(|v| *v) == Some(true))
                        .count();
                    let ratio_u8 = ((have_cnt * 100) / (end - start)) as u8;
                    bar.push(ratio_u8);
                }
                (total, bar)
            }
            Err(_) => (0, Vec::new()),
        };

        let peers = match api.api_peer_stats(
            TorrentIdOrHash::Id(handle.id()),
            Default::default(),
        ) {
            Ok(snap) => snap
                .peers
                .into_iter()
                .take(100)
                .map(|(addr, p)| PeerSummary {
                    addr,
                    state: p.state.to_string(),
                    downloaded_bytes: p.counters.fetched_bytes,
                    uploaded_bytes: 0,
                    errors: p.counters.errors,
                })
                .collect(),
            Err(_) => Vec::new(),
        };

        Ok(TorrentInspectorDetail {
            id: handle.id(),
            info_hash,
            name,
            is_private,
            is_sequential: handle.shared().is_sequential(),
            piece_count,
            piece_have_bitmap,
            trackers,
            files,
            peers,
            malware_report,
        })
    }

    async fn pause(&self, id_or_hash: &str) -> Result<()> {
        let guard = self.session.read().await;
        let session = guard.as_ref().context("Session halted")?;
        let handle = Self::resolve_handle(session, id_or_hash)?;
        session.pause(&handle).await
    }

    async fn resume(&self, id_or_hash: &str) -> Result<()> {
        let guard = self.session.read().await;
        let session = guard
            .as_ref()
            .context("Session halted by VPN Sentinel — connect VPN first")?;
        let handle = Self::resolve_handle(session, id_or_hash)?;
        session.unpause(&handle).await
    }

    async fn pause_all(&self) -> Result<()> {
        let guard = self.session.read().await;
        let Some(ref session) = *guard else {
            return Ok(());
        };
        let handles: Vec<Arc<ManagedTorrent>> =
            session.with_torrents(|it| it.map(|(_, h)| h.clone()).collect());
        for h in handles {
            let _ = session.pause(&h).await;
        }
        Ok(())
    }

    async fn resume_all(&self) -> Result<()> {
        let guard = self.session.read().await;
        let session = guard
            .as_ref()
            .context("VPN Sentinel Fail-Closed lock active — connect VPN first")?;
        let handles: Vec<Arc<ManagedTorrent>> =
            session.with_torrents(|it| it.map(|(_, h)| h.clone()).collect());
        for h in handles {
            let _ = session.unpause(&h).await;
        }
        Ok(())
    }

    async fn delete(&self, id_or_hash: &str, delete_files: bool) -> Result<()> {
        let guard = self.session.read().await;
        let session = guard.as_ref().context("Session halted")?;
        let handle = Self::resolve_handle(session, id_or_hash)?;
        let hash = hex::encode(handle.info_hash().0);
        session
            .delete(TorrentIdOrHash::Id(handle.id()), delete_files)
            .await?;
        self.extra_meta.write().remove(&hash);
        Ok(())
    }

    async fn set_sequential(&self, id_or_hash: &str, sequential: bool) -> Result<()> {
        let guard = self.session.read().await;
        let session = guard.as_ref().context("Session halted")?;
        let handle = Self::resolve_handle(session, id_or_hash)?;
        handle.shared().set_sequential(sequential);
        Ok(())
    }

    async fn update_selected_files(&self, id_or_hash: &str, files: Vec<usize>) -> Result<()> {
        let guard = self.session.read().await;
        let session = guard.as_ref().context("Session halted")?;
        let handle = Self::resolve_handle(session, id_or_hash)?;
        let set: std::collections::HashSet<usize> = files.into_iter().collect();
        session.update_only_files(&handle, &set).await
    }

    async fn update_rate_limits(&self, down_bps: Option<u32>, up_bps: Option<u32>) {
        {
            let mut cfg = self.config.write();
            cfg.download_limit_bps = down_bps;
            cfg.upload_limit_bps = up_bps;
        }
        let guard = self.session.read().await;
        if let Some(ref session) = *guard {
            session
                .ratelimits
                .set_download_bps(down_bps.and_then(NonZeroU32::new));
            session
                .ratelimits
                .set_upload_bps(up_bps.and_then(NonZeroU32::new));
        }
    }

    async fn open_file_stream(
        &self,
        id_or_hash: &str,
        file_index: usize,
    ) -> Result<(Box<dyn AsyncSeekableStream>, u64, String)> {
        let guard = self.session.read().await;
        let session = guard
            .as_ref()
            .context("Session halted by VPN Sentinel — connect VPN to stream")?;
        let handle = Self::resolve_handle(session, id_or_hash)?;
        // Automatically engage sequential + tail pre-fetch priority window when streaming starts
        handle.shared().set_sequential(true);
        if handle.live().is_none() && !handle.stats().finished {
            let _ = session.unpause(&handle).await;
        }
        let filename = handle
            .with_metadata(|m| {
                m.file_infos
                    .get(file_index)
                    .map(|fi| fi.relative_filename.to_string_lossy().into_owned())
            })?
            .ok_or_else(|| anyhow!("File index {} out of range", file_index))?;

        let stream = handle.stream(file_index).await?;
        let len = stream.len();
        Ok((Box::new(stream), len, filename))
    }

    async fn halt_network_immediately(&self) {
        let mut guard = self.session.write().await;
        if let Some(old_session) = guard.take() {
            warn!("VPN Sentinel Fail-Closed: immediately halting all BitTorrent sockets (0 B/s)");
            old_session.stop().await;
        }
    }

    async fn rebind_session(&self, new_cfg: EngineConfig) -> Result<()> {
        let mut guard = self.session.write().await;
        if let Some(old_session) = guard.take() {
            info!("Stopping previous BitTorrent session before interface rebind");
            old_session.stop().await;
        }
        *self.config.write() = new_cfg.clone();
        let rebuilt = Self::build_session(&new_cfg).await?;
        *guard = Some(rebuilt);
        Ok(())
    }
}
