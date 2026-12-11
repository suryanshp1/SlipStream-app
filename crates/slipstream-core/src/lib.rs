pub mod automation;
pub mod daemon;
pub mod engine;
pub mod mcp;
pub mod power;
pub mod search;
pub mod security;
pub mod services;

pub use daemon::{
    normalize_open_target, AppSettings, DaemonUiEvent, NetworkTransparencyReport, SlipstreamDaemon,
    TelemetrySnapshot,
};
pub use engine::{
    AddRequest, EngineConfig, IntakePreview, LibrqbitEngine, TorrentEngine, TorrentInspectorDetail,
    TorrentSummary,
};
pub use librqbit::EncryptionMode;
pub use slipstream_net::{NetworkInterfaceInfo, ShieldStatus, VpnDiagnostics, VpnMode};
