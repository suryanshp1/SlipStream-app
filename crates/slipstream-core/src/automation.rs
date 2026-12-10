//! RSS Auto-Downloader (Regex Rules), Watch Folders, Alt-Speed Scheduler & Post-Download Hooks (PRD FR-11).

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result};
use chrono::{Datelike, Local, Timelike};
use regex::Regex;
use serde::{Deserialize, Serialize};
use tokio::process::Command;
use tracing::{info, warn};

use crate::search::parse_torznab_xml;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RssRule {
    pub id: String,
    pub name: String,
    pub feed_url: String,
    pub must_match_regex: String,
    pub must_not_match_regex: Option<String>,
    pub save_path: Option<String>,
    pub category: Option<String>,
    pub enabled: bool,
    pub poll_interval_mins: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AltSpeedSchedule {
    pub enabled: bool,
    /// Alt download speed limit in KiB/s (0 = unlimited).
    pub alt_download_kbps: u64,
    /// Alt upload speed limit in KiB/s (0 = unlimited).
    pub alt_upload_kbps: u64,
    /// Start hour (0..23) in local time.
    pub start_hour: u8,
    /// End hour (0..23) in local time.
    pub end_hour: u8,
    /// Bitmask of active weekdays (Mon=1..Sun=7 -> bit 0..6, default 0x7F = every day).
    pub days_mask: u8,
}

impl Default for AltSpeedSchedule {
    fn default() -> Self {
        Self {
            enabled: false,
            alt_download_kbps: 5_120, // 5 MiB/s
            alt_upload_kbps: 1_024,   // 1 MiB/s
            start_hour: 9,
            end_hour: 18,
            days_mask: 0b0001_1111, // Mon-Fri
        }
    }
}

impl AltSpeedSchedule {
    pub fn should_engage_now(&self) -> bool {
        if !self.enabled {
            return false;
        }
        let now = Local::now();
        let weekday_idx = now.weekday().num_days_from_monday() as u8;
        if (self.days_mask & (1 << weekday_idx)) == 0 {
            return false;
        }
        let h = now.hour() as u8;
        if self.start_hour <= self.end_hour {
            h >= self.start_hour && h < self.end_hour
        } else {
            // Overnight window e.g. 22 -> 07
            h >= self.start_hour || h < self.end_hour
        }
    }
}

#[derive(Debug, Clone)]
pub struct MatchedRssGrab {
    pub rule_name: String,
    pub title: String,
    pub download_url: String,
    pub save_path: Option<String>,
    pub category: Option<String>,
}

/// Evaluates an RSS feed against a user's regex auto-download rule, skipping previously grabbed GUIDs/URLs.
pub async fn evaluate_rss_rule(
    rule: &RssRule,
    seen_history: &mut HashSet<String>,
    bound_interface: Option<&str>,
) -> Result<Vec<MatchedRssGrab>> {
    if !rule.enabled {
        return Ok(Vec::new());
    }
    let include_re = Regex::new(&rule.must_match_regex)
        .with_context(|| format!("Invalid RSS regex in rule '{}'", rule.name))?;
    let exclude_re = match rule.must_not_match_regex.as_deref() {
        Some(pat) if !pat.trim().is_empty() => Some(Regex::new(pat)?),
        _ => None,
    };

    let mut builder = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent("Slipstream/1.0.0");
    #[cfg(not(windows))]
    if let Some(iface) = bound_interface {
        builder = builder.interface(iface);
    }
    let client = builder.build()?;
    let xml = client.get(&rule.feed_url).send().await?.text().await?;
    let items = parse_torznab_xml(&xml, &rule.id, &rule.name)?;

    let mut grabs = Vec::new();
    for item in items {
        let key = item
            .info_hash
            .clone()
            .unwrap_or_else(|| item.download_url.clone());
        if seen_history.contains(&key) {
            continue;
        }
        if !include_re.is_match(&item.title) {
            continue;
        }
        if let Some(ref ex) = exclude_re {
            if ex.is_match(&item.title) {
                continue;
            }
        }
        seen_history.insert(key);
        grabs.push(MatchedRssGrab {
            rule_name: rule.name.clone(),
            title: item.title,
            download_url: item.download_url,
            save_path: rule.save_path.clone(),
            category: rule.category.clone(),
        });
    }
    Ok(grabs)
}

/// Scans a user-configured Watch Folder for newly dropped `.torrent` or `.magnet` files,
/// returning `(path, raw_bytes_or_magnet)` and renaming ingested files to `.added` so they aren't re-queued.
pub fn scan_watch_folder(folder: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let ext = p
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ext == "torrent" || ext == "magnet" {
            if let Ok(bytes) = std::fs::read(&p) {
                let mut archived = p.clone().into_os_string();
                archived.push(".added");
                let _ = std::fs::rename(&p, PathBuf::from(archived));
                found.push((p, bytes));
            }
        }
    }
    found
}

/// Executes an optional user-configured post-download shell hook asynchronously with environment variables
/// (`SLIPSTREAM_TORRENT_NAME`, `SLIPSTREAM_TORRENT_HASH`, `SLIPSTREAM_SAVE_PATH`).
pub async fn run_post_download_hook(
    script_cmd: &str,
    torrent_name: &str,
    info_hash: &str,
    save_path: &Path,
) {
    let trimmed = script_cmd.trim();
    if trimmed.is_empty() {
        return;
    }
    info!(torrent_name, "Executing post-download shell hook");
    let res = Command::new("/bin/zsh")
        .arg("-c")
        .arg(trimmed)
        .env("SLIPSTREAM_TORRENT_NAME", torrent_name)
        .env("SLIPSTREAM_TORRENT_HASH", info_hash)
        .env("SLIPSTREAM_SAVE_PATH", save_path.to_string_lossy().as_ref())
        .status()
        .await;
    if let Err(e) = res {
        warn!("Post-download shell hook failed: {e}");
    }
}
