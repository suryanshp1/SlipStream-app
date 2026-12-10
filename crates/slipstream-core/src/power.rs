//! MacBook Power, Thermal & Low-Disk Space Guard (PRD FR-07).
//!
//! - Direct macOS IOKit `IOPMAssertionCreateWithName` / `IOPMAssertionRelease` FFI bindings
//!   (supports both `PreventUserIdleSystemSleep` and AC-only `PreventSystemSleep` for closed-lid
//!   desk setups without `sudo pmset`).
//! - Live battery percentage & AC power detection via `/usr/bin/pmset -g batt`.
//! - Live macOS thermal pressure monitoring via `NSProcessInfo.processInfo.thermalState` (`objc2`).
//! - Automatic assertion release when queues go idle, battery falls below `battery_floor_pct`
//!   (default 20%), or thermal state reaches `Serious` / `Critical`.
//! - Destination volume Low-Disk Space Guard via POSIX `statvfs(2)` checking every 15s and
//!   pausing downloads before crossing configurable free-space floors (default 5% or 2 GiB).

use std::{ffi::CString, io, path::Path};

use anyhow::{bail, Result};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::process::Command;
use tracing::{debug, info, warn};

#[cfg(target_os = "macos")]
mod iokit_pm {
    use std::ffi::c_void;

    pub type IOPMAssertionID = u32;
    pub type IOReturn = i32;
    pub type CFStringRef = *const c_void;
    pub type CFAllocatorRef = *const c_void;
    pub type CFStringEncoding = u32;

    pub const K_CF_STRING_ENCODING_UTF8: CFStringEncoding = 0x0800_0100;
    pub const K_IOPM_ASSERTION_LEVEL_ON: u32 = 255;

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        pub fn IOPMAssertionCreateWithName(
            assertion_type: CFStringRef,
            assertion_level: u32,
            assertion_name: CFStringRef,
            assertion_id: *mut IOPMAssertionID,
        ) -> IOReturn;

        pub fn IOPMAssertionRelease(assertion_id: IOPMAssertionID) -> IOReturn;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        pub fn CFStringCreateWithCString(
            alloc: CFAllocatorRef,
            c_str: *const libc::c_char,
            encoding: CFStringEncoding,
        ) -> CFStringRef;

        pub fn CFRelease(cf: *const c_void);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThermalLevel {
    Nominal,
    Fair,
    Serious,
    Critical,
}

impl ThermalLevel {
    pub fn is_overheating(self) -> bool {
        matches!(self, ThermalLevel::Serious | ThermalLevel::Critical)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PowerAndDiskStatus {
    pub assertion_active: bool,
    pub assertion_mode: String,
    pub on_ac_power: bool,
    pub battery_percent: Option<u8>,
    pub thermal_level: ThermalLevel,
    pub disk_total_bytes: u64,
    pub disk_free_bytes: u64,
    pub disk_free_percent: f64,
    pub low_disk_paused: bool,
    pub status_note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PowerDiskConfig {
    pub prevent_idle_sleep: bool,
    pub closed_lid_ac_sleep_override: bool,
    pub battery_floor_percent: u8,
    pub pause_on_thermal_serious: bool,
    pub low_disk_guard_enabled: bool,
    pub low_disk_min_percent: f64,
    pub low_disk_min_bytes: u64,
}

impl Default for PowerDiskConfig {
    fn default() -> Self {
        Self {
            prevent_idle_sleep: true,
            closed_lid_ac_sleep_override: false,
            battery_floor_percent: 20,
            pause_on_thermal_serious: true,
            low_disk_guard_enabled: true,
            low_disk_min_percent: 5.0,
            low_disk_min_bytes: 2 * 1024 * 1024 * 1024, // 2 GiB
        }
    }
}

pub struct PowerAssertionManager {
    active_id: Mutex<Option<(u32, String)>>,
}

impl Default for PowerAssertionManager {
    fn default() -> Self {
        Self {
            active_id: Mutex::new(None),
        }
    }
}

impl PowerAssertionManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_active(&self) -> bool {
        self.active_id.lock().is_some()
    }

    pub fn current_mode(&self) -> String {
        self.active_id
            .lock()
            .as_ref()
            .map(|(_, m)| m.clone())
            .unwrap_or_else(|| "none".to_string())
    }

    /// Acquires a native macOS `IOPMAssertion` visible in `pmset -g assertions`.
    pub fn acquire(&self, closed_lid_ac_mode: bool) -> Result<()> {
        let desired_type = if closed_lid_ac_mode {
            "PreventSystemSleep"
        } else {
            "PreventUserIdleSystemSleep"
        };

        {
            let guard = self.active_id.lock();
            if let Some((_, ref existing_mode)) = *guard {
                if existing_mode == desired_type {
                    return Ok(());
                }
            }
        }
        // Release any previous assertion type before acquiring new one
        self.release();

        #[cfg(target_os = "macos")]
        unsafe {
            use iokit_pm::*;
            let c_type = CString::new(desired_type)?;
            let c_reason =
                CString::new("Slipstream Active BitTorrent Transfer (Battery & Thermal Guarded)")?;
            let cf_type = CFStringCreateWithCString(
                std::ptr::null(),
                c_type.as_ptr(),
                K_CF_STRING_ENCODING_UTF8,
            );
            let cf_reason = CFStringCreateWithCString(
                std::ptr::null(),
                c_reason.as_ptr(),
                K_CF_STRING_ENCODING_UTF8,
            );
            let mut assertion_id: IOPMAssertionID = 0;
            let kr = IOPMAssertionCreateWithName(
                cf_type,
                K_IOPM_ASSERTION_LEVEL_ON,
                cf_reason,
                &mut assertion_id,
            );
            if !cf_type.is_null() {
                CFRelease(cf_type);
            }
            if !cf_reason.is_null() {
                CFRelease(cf_reason);
            }
            if kr != 0 {
                bail!("IOPMAssertionCreateWithName returned IOReturn={}", kr);
            }
            info!(
                assertion_id,
                mode = desired_type,
                "Acquired macOS IOPMAssertion sleep guard"
            );
            *self.active_id.lock() = Some((assertion_id, desired_type.to_string()));
        }

        Ok(())
    }

    pub fn release(&self) {
        if let Some((id, mode)) = self.active_id.lock().take() {
            #[cfg(target_os = "macos")]
            unsafe {
                let kr = iokit_pm::IOPMAssertionRelease(id);
                debug!(assertion_id = id, mode, kr, "Released macOS IOPMAssertion");
            }
        }
    }
}

impl Drop for PowerAssertionManager {
    fn drop(&mut self) {
        self.release();
    }
}

/// Queries live macOS thermal pressure via `NSProcessInfo.processInfo.thermalState`.
pub fn read_macos_thermal_level() -> ThermalLevel {
    #[cfg(target_os = "macos")]
    {
        use objc2_foundation::{NSProcessInfo, NSProcessInfoThermalState};
        let info = NSProcessInfo::processInfo();
        let state = info.thermalState();
        if state == NSProcessInfoThermalState::Nominal {
            ThermalLevel::Nominal
        } else if state == NSProcessInfoThermalState::Fair {
            ThermalLevel::Fair
        } else if state == NSProcessInfoThermalState::Serious {
            ThermalLevel::Serious
        } else {
            ThermalLevel::Critical
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        ThermalLevel::Nominal
    }
}

/// Reads live AC power & battery percentage via `/usr/bin/pmset -g batt`.
/// Desktop Macs (Mac mini, Mac Studio, iMac) without an internal battery report `(true, None)`.
pub async fn read_macos_battery_state() -> (bool, Option<u8>) {
    let Ok(out) = Command::new("/usr/bin/pmset")
        .args(["-g", "batt"])
        .output()
        .await
    else {
        return (true, None);
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let on_ac = text.contains("AC Power");
    let mut pct: Option<u8> = None;
    for token in text.split_whitespace() {
        if let Some(num_part) = token.strip_suffix("%;") .or_else(|| token.strip_suffix('%')) {
            let digits: String = num_part.chars().filter(|c| c.is_ascii_digit()).collect();
            if let Ok(v) = digits.parse::<u8>() {
                pct = Some(v.min(100));
                break;
            }
        }
    }
    (on_ac, pct)
}

/// Queries destination filesystem total & available bytes using POSIX `statvfs(2)`.
pub fn query_volume_space(path: &Path) -> Result<(u64, u64)> {
    let target = if path.exists() {
        path.to_path_buf()
    } else if let Some(parent) = path.parent().filter(|p| p.exists()) {
        parent.to_path_buf()
    } else {
        Path::new("/").to_path_buf()
    };

    let c_path = CString::new(target.to_string_lossy().as_bytes())?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) };
    if rc != 0 {
        bail!("statvfs failed on {:?}: {}", target, io::Error::last_os_error());
    }
    let frsize = if stat.f_frsize > 0 {
        stat.f_frsize as u64
    } else {
        stat.f_bsize as u64
    };
    let total = (stat.f_blocks as u64).saturating_mul(frsize);
    let avail = (stat.f_bavail as u64).saturating_mul(frsize);
    Ok((total, avail))
}

/// Evaluates all power, thermal, and disk guards for a single daemon tick.
pub async fn evaluate_guards(
    pm: &PowerAssertionManager,
    cfg: &PowerDiskConfig,
    download_dir: &Path,
    has_active_transfers: bool,
) -> PowerAndDiskStatus {
    let (on_ac, battery_pct) = read_macos_battery_state().await;
    let thermal = read_macos_thermal_level();
    let (total_bytes, free_bytes) = query_volume_space(download_dir).unwrap_or((1, 1));
    let free_pct = if total_bytes > 0 {
        (free_bytes as f64 / total_bytes as f64) * 100.0
    } else {
        100.0
    };

    let low_disk = cfg.low_disk_guard_enabled
        && (free_pct < cfg.low_disk_min_percent || free_bytes < cfg.low_disk_min_bytes);

    let below_battery_floor = !on_ac
        && battery_pct
            .map(|b| b < cfg.battery_floor_percent)
            .unwrap_or(false);

    let thermal_tripped = cfg.pause_on_thermal_serious && thermal.is_overheating();

    let mut note = String::from("Nominal");
    if low_disk {
        pm.release();
        note = format!(
            "Low-Disk Guard tripped ({:.1}% / {:.2} GB free) — active downloads auto-paused",
            free_pct,
            free_bytes as f64 / 1_073_741_824.0
        );
        warn!("{}", note);
    } else if thermal_tripped {
        pm.release();
        note = format!("Thermal Guard released sleep lock ({:?} thermal load)", thermal);
        warn!("{}", note);
    } else if below_battery_floor {
        pm.release();
        note = format!(
            "Battery below {}% floor ({}%) — released sleep assertion",
            cfg.battery_floor_percent,
            battery_pct.unwrap_or(0)
        );
    } else if has_active_transfers && cfg.prevent_idle_sleep {
        let use_closed_lid = cfg.closed_lid_ac_sleep_override && on_ac;
        if let Err(e) = pm.acquire(use_closed_lid) {
            warn!("Failed to acquire IOPMAssertion: {e}");
        } else {
            note = format!("Active transfer sleep guard ({})", pm.current_mode());
        }
    } else {
        pm.release();
        note = "Idle — macOS sleep permitted".into();
    }

    PowerAndDiskStatus {
        assertion_active: pm.is_active(),
        assertion_mode: pm.current_mode(),
        on_ac_power: on_ac,
        battery_percent: battery_pct,
        thermal_level: thermal,
        disk_total_bytes: total_bytes,
        disk_free_bytes: free_bytes,
        disk_free_percent: (free_pct * 10.0).round() / 10.0,
        low_disk_paused: low_disk,
        status_note: note,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_iopm_assertion_acquire_and_release() {
        let pm = PowerAssertionManager::new();
        pm.acquire(false).expect("IOPMAssertionCreateWithName must succeed on macOS");
        assert!(pm.is_active());
        assert_eq!(pm.current_mode(), "PreventUserIdleSystemSleep");
        pm.release();
        assert!(!pm.is_active());
    }

    #[test]
    fn test_statvfs_volume_space() {
        let (total, free) = query_volume_space(Path::new("/")).unwrap();
        assert!(total > 1_000_000_000);
        assert!(free <= total);
    }
}
