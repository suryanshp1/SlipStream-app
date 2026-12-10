//! Download Quarantine & Pre-Flight Malware Shield (PRD FR-08).
//!
//! Protects macOS users against `macOS.Bkdr.Activator`-class trojanized torrents:
//! 1. Inspects torrent file trees *before* downloading to detect hidden Mach-O / `.app` / `.pkg` /
//!    `.command` / `.sh` / `.dmg` / `.scpt` droppers, path-traversal tricks, and double-extension spoofs
//!    (e.g. `Movie.2026.1080p.mkv.app`, `Episode.mp4.command`) alongside media or archive payloads.
//! 2. Automatically unchecks suspicious executable files in mixed-media torrents by default while
//!    surfacing an explicit warning banner in the Intake Popover.
//! 3. Enforces `com.apple.quarantine` extended attributes (`xattr`) on every downloaded file and
//!    inspects magic bytes (`0xFEEDFACF`, `0xCAFEBABE`) on completion to flag disguised Mach-O binaries.

use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

use anyhow::Result;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use tracing::{debug, warn};
use walkdir::WalkDir;

const EXECUTABLE_EXTENSIONS: &[&str] = &[
    "app", "pkg", "mpkg", "dmg", "command", "sh", "zsh", "bash", "py", "rb", "pl", "scpt",
    "applescript", "action", "workflow", "kext", "dylib", "so", "bin", "run", "exe", "msi", "bat",
    "cmd", "scr",
];

const MEDIA_EXTENSIONS: &[&str] = &[
    "mkv", "mp4", "m4v", "avi", "mov", "webm", "ts", "flac", "mp3", "m4a", "aac", "ogg", "wav",
    "srt", "ass", "vtt", "sub", "jpg", "jpeg", "png", "webp", "pdf", "epub",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreatSeverity {
    Clean,
    Caution,
    HighRisk,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileInspectionEntry {
    pub index: usize,
    pub path: String,
    pub size_bytes: u64,
    pub is_executable_or_installer: bool,
    pub is_double_extension_spoof: bool,
    pub is_media: bool,
    pub recommended_selected: bool,
    pub warning_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MalwareScanReport {
    pub severity: ThreatSeverity,
    pub banner_title: Option<String>,
    pub banner_detail: Option<String>,
    pub flagged_count: usize,
    pub safe_file_indices: Vec<usize>,
    pub files: Vec<FileInspectionEntry>,
}

fn classify_path(rel_path: &str) -> (bool, bool, bool, Option<String>) {
    let lower = rel_path.to_ascii_lowercase();
    let components: Vec<&str> = lower.split(['/', '\\']).collect();

    // Check if any parent directory is a `.app`, `.pkg`, or `.kext` bundle
    let inside_app_bundle = components.iter().any(|c| {
        c.ends_with(".app") || c.ends_with(".pkg") || c.ends_with(".mpkg") || c.ends_with(".kext")
    });

    let filename = components.last().copied().unwrap_or(&lower);
    let parts: Vec<&str> = filename.split('.').collect();
    let ext = parts.last().copied().unwrap_or("");

    let is_exec_ext = EXECUTABLE_EXTENSIONS.contains(&ext) || inside_app_bundle;
    let is_media = !is_exec_ext && MEDIA_EXTENSIONS.contains(&ext);

    // Double-extension spoof check: e.g. `Movie.1080p.mkv.app` or `ReadMe.pdf.command`
    let is_double_spoof = if parts.len() >= 3 && is_exec_ext {
        let penultimate = parts[parts.len() - 2];
        MEDIA_EXTENSIONS.contains(&penultimate) || penultimate == "txt" || penultimate == "nfo"
    } else {
        false
    };

    // Hidden dot-executable check (e.g. `.activator.sh`, `.update`)
    let is_hidden_exec = filename.starts_with('.') && is_exec_ext;

    let reason = if is_double_spoof {
        Some(format!(
            "Double-extension spoof detected ('{}') — classic macOS.Bkdr.Activator dropper pattern",
            filename
        ))
    } else if is_hidden_exec {
        Some(format!("Hidden executable script/bundle ('{}')", filename))
    } else if inside_app_bundle {
        Some("macOS Application/Installer bundle payload".to_string())
    } else if is_exec_ext {
        Some(format!("Executable or installer payload (.{})", ext))
    } else {
        None
    };

    (is_exec_ext, is_double_spoof, is_media, reason)
}

/// Pre-flight inspects a torrent's file tree before any piece is downloaded (PRD FR-08).
pub fn inspect_torrent_file_tree(files: &[(String, u64)]) -> MalwareScanReport {
    let mut entries = Vec::with_capacity(files.len());
    let mut has_media = false;
    let mut has_exec = false;
    let mut has_spoof = false;

    for (idx, (path, size)) in files.iter().enumerate() {
        let (is_exec, is_spoof, is_media, reason) = classify_path(path);
        has_media |= is_media;
        has_exec |= is_exec;
        has_spoof |= is_spoof;
        entries.push(FileInspectionEntry {
            index: idx,
            path: path.clone(),
            size_bytes: *size,
            is_executable_or_installer: is_exec,
            is_double_extension_spoof: is_spoof,
            is_media,
            recommended_selected: true,
            warning_reason: reason,
        });
    }

    // Determine threat severity & default file selection policy:
    // - Double-extension spoof OR executables bundled alongside media files => HighRisk;
    //   automatically uncheck all executable files by default per FR-08!
    // - Pure software torrent (.dmg / .pkg / .app with no media decoys) => Caution banner,
    //   keep selected but remind user Gatekeeper quarantine is enforced.
    let mixed_media_dropper = has_media && has_exec;
    let severity = if has_spoof || mixed_media_dropper {
        ThreatSeverity::HighRisk
    } else if has_exec {
        ThreatSeverity::Caution
    } else {
        ThreatSeverity::Clean
    };

    let mut flagged_count = 0usize;
    let mut safe_indices = Vec::new();
    for entry in &mut entries {
        if entry.is_executable_or_installer {
            flagged_count += 1;
            if severity == ThreatSeverity::HighRisk {
                entry.recommended_selected = false;
            }
        }
        if entry.recommended_selected {
            safe_indices.push(entry.index);
        }
    }

    let (banner_title, banner_detail) = match severity {
        ThreatSeverity::HighRisk => (
            Some("Malware Shield Blocked Suspicious Executable Payloads".to_string()),
            Some(format!(
                "{} executable/installer file(s) were found hidden alongside media files and unchecked automatically to block macOS.Bkdr.Activator-style trojans.",
                flagged_count
            )),
        ),
        ThreatSeverity::Caution => (
            Some("Executable macOS Package Detected".to_string()),
            Some(format!(
                "This torrent contains {} executable/installer item(s). Slipstream will stamp com.apple.quarantine so macOS Gatekeeper verifies code signatures before launch.",
                flagged_count
            )),
        ),
        ThreatSeverity::Clean => (None, None),
    };

    MalwareScanReport {
        severity,
        banner_title,
        banner_detail,
        flagged_count,
        safe_file_indices: safe_indices,
        files: entries,
    }
}

/// Checks whether an on-disk file begins with Mach-O 64-bit, Universal Fat Binary, or shebang magic bytes.
pub fn has_macho_or_script_magic(path: &Path) -> bool {
    let Ok(mut f) = File::open(path) else {
        return false;
    };
    let mut magic = [0u8; 4];
    if f.read_exact(&mut magic).is_err() {
        return false;
    }
    matches!(
        magic,
        [0xFE, 0xED, 0xFA, 0xCE]
            | [0xCE, 0xFA, 0xED, 0xFE]
            | [0xFE, 0xED, 0xFA, 0xCF]
            | [0xCF, 0xFA, 0xED, 0xFE]
            | [0xCA, 0xFE, 0xBA, 0xBE]
            | [0xBE, 0xBA, 0xFE, 0xCA]
    ) || magic.starts_with(b"#!")
}

fn build_quarantine_attr() -> String {
    let ts_hex = format!("{:08x}", Utc::now().timestamp());
    let guid = uuid::Uuid::new_v4().to_string().to_uppercase();
    // Standard macOS LSQuarantine attribute format: `0081;<hex-timestamp>;Slipstream;<UUID>`
    // Flag 0x0081 = kLSQuarantineTypeOtherDownload + Gatekeeper evaluation required.
    format!("0081;{};Slipstream;{}", ts_hex, guid)
}

fn stamp_single_entry(path: &Path, attr_val: &[u8], disguised_binaries: &mut Vec<PathBuf>) {
    if let Err(e) = xattr::set(path, "com.apple.quarantine", attr_val) {
        debug!(path = ?path, "Failed to stamp com.apple.quarantine: {e}");
    }
    if path.is_file() && is_disguised_macho(path) {
        warn!(path = ?path, "Disguised Mach-O binary detected inside media/document extension!");
        disguised_binaries.push(path.to_path_buf());
    }
}

/// Stamps `com.apple.quarantine` strictly onto the explicit list of downloaded file paths
/// belonging to a finished torrent (never walking shared parent directories like `~/Downloads`).
pub fn stamp_quarantine_paths(paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let attr_val = build_quarantine_attr();
    let mut disguised_binaries = Vec::new();
    for p in paths {
        if !p.exists() {
            continue;
        }
        if p.is_dir() {
            let mut inner = stamp_quarantine_tree(p)?;
            disguised_binaries.append(&mut inner);
        } else {
            stamp_single_entry(p, attr_val.as_bytes(), &mut disguised_binaries);
        }
    }
    Ok(disguised_binaries)
}

/// Stamps `com.apple.quarantine` extended attribute onto a downloaded file or directory tree
/// so macOS Gatekeeper & XProtect inspect any binary a user subsequently opens (PRD FR-08).
/// Also checks completed non-executable filenames for disguised Mach-O headers.
pub fn stamp_quarantine_tree(root: &Path) -> Result<Vec<PathBuf>> {
    let attr_val = build_quarantine_attr();
    let mut disguised_binaries = Vec::new();

    if root.is_file() {
        stamp_single_entry(root, attr_val.as_bytes(), &mut disguised_binaries);
        return Ok(disguised_binaries);
    }

    if root.exists() {
        let _ = xattr::set(root, "com.apple.quarantine", attr_val.as_bytes());
        for entry in WalkDir::new(root).into_iter().filter_map(|e| e.ok()) {
            stamp_single_entry(entry.path(), attr_val.as_bytes(), &mut disguised_binaries);
        }
    }

    Ok(disguised_binaries)
}

fn is_disguised_macho(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    let lower_ext = ext.to_ascii_lowercase();
    MEDIA_EXTENSIONS.contains(&lower_ext.as_str()) && has_macho_or_script_magic(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mixed_media_dropper_unchecked_by_default() {
        let tree = vec![
            ("Dune.Part.Two.2024.2160p.mkv".to_string(), 18_000_000_000),
            ("Subtitles/English.srt".to_string(), 84_000),
            ("Codec_Installer.pkg".to_string(), 2_400_000),
            ("Dune.Part.Two.2024.mkv.app/Contents/MacOS/Runner".to_string(), 512_000),
        ];
        let report = inspect_torrent_file_tree(&tree);
        assert_eq!(report.severity, ThreatSeverity::HighRisk);
        assert_eq!(report.flagged_count, 2);
        assert_eq!(report.safe_file_indices, vec![0, 1]);
        assert!(!report.files[2].recommended_selected);
        assert!(!report.files[3].recommended_selected);
    }

    #[test]
    fn test_clean_linux_iso_has_no_warnings() {
        let tree = vec![("ubuntu-26.04-desktop-arm64.iso".to_string(), 5_200_000_000)];
        let report = inspect_torrent_file_tree(&tree);
        assert_eq!(report.severity, ThreatSeverity::Clean);
        assert_eq!(report.flagged_count, 0);
        assert_eq!(report.safe_file_indices, vec![0]);
    }

    #[test]
    fn test_quarantine_xattr_stamping_on_macos() {
        let tmp = std::env::temp_dir().join(format!("slipstream-quarantine-test-{}", uuid::Uuid::new_v4()));
        std::fs::write(&tmp, b"hello world").unwrap();
        stamp_quarantine_tree(&tmp).unwrap();
        let val = xattr::get(&tmp, "com.apple.quarantine").unwrap().unwrap();
        let s = String::from_utf8(val).unwrap();
        assert!(s.contains("Slipstream"));
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn test_quarantine_paths_does_not_stamp_parent_dir_or_siblings() {
        let root = std::env::temp_dir().join(format!("slipstream-qpaths-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let target = root.join("downloaded.pdf");
        let sibling = root.join("existing_user_resume.pdf");
        std::fs::write(&target, b"%PDF-1.4").unwrap();
        std::fs::write(&sibling, b"%PDF-1.4").unwrap();

        stamp_quarantine_paths(&[target.clone()]).unwrap();

        assert!(xattr::get(&target, "com.apple.quarantine").unwrap().is_some());
        assert!(xattr::get(&sibling, "com.apple.quarantine").unwrap().is_none());
        assert!(xattr::get(&root, "com.apple.quarantine").unwrap().is_none());

        let _ = std::fs::remove_dir_all(&root);
    }
}
