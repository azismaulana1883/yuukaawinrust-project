//! Game Booster: RAM working-set trim, standby purge, power plan switch, and background app throttling.
use std::{
    collections::HashMap,
    os::windows::process::CommandExt,
    process::{Command, Stdio},
};
use windows_sys::Win32::{
    Foundation::CloseHandle,
    System::{
        ProcessStatus::K32EmptyWorkingSet,
        SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
        Threading::{HIGH_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION, PROCESS_SET_QUOTA, SetPriorityClass},
    },
    UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
};

use crate::sleeper::{self, SleepState};

const NO_WINDOW: u32 = 0x0800_0000;
const HIGH_PERF_GUID: &str = "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c";

/// Live system memory summary.
#[derive(Clone, Copy, Debug, Default)]
pub struct RamStatus {
    pub total_bytes: u64,
    pub avail_bytes: u64,
    pub load_pct: u32,
}

impl RamStatus {
    pub fn used_bytes(self) -> u64 {
        self.total_bytes.saturating_sub(self.avail_bytes)
    }
}

/// Active Game Boost session state so everything can be restored cleanly.
#[derive(Clone, Debug, Default)]
pub struct BoostSession {
    pub active: bool,
    pub previous_power_guid: Option<String>,
    pub boosted_pid: Option<u32>,
    pub auto_eco_apps: Vec<(u32, String)>,
    pub last_fg_pid: u32,
    pub last_fg_exe: String,
    pub standby_purged: bool,
    pub last_freed_bytes: u64,
}

/// Common background apps suitable for automatic Eco Mode during gaming.
const BOOST_ECO_TARGETS: &[&str] = &[
    "chrome.exe",
    "msedge.exe",
    "brave.exe",
    "firefox.exe",
    "opera.exe",
    "onedrive.exe",
    "dropbox.exe",
    "spotify.exe",
    "steamwebhelper.exe",
    "epicwebhelper.exe",
    "adobeupdater.exe",
];

pub fn ram_status() -> RamStatus {
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    if unsafe { GlobalMemoryStatusEx(&mut m) } != 0 {
        RamStatus {
            total_bytes: m.ullTotalPhys,
            avail_bytes: m.ullAvailPhys,
            load_pct: m.dwMemoryLoad,
        }
    } else {
        RamStatus::default()
    }
}

/// Trims working sets of non-protected background processes and purges standby list when elevated.
pub fn trim_ram(exclude_pid: Option<u32>) -> (usize, u64) {
    let before = ram_status().avail_bytes;
    let procs = sleeper::list_processes(&HashMap::new());
    let mut trimmed = 0usize;
    for p in procs {
        if p.protected || Some(p.pid) == exclude_pid {
            continue;
        }
        unsafe {
            let h = OpenProcess(PROCESS_SET_QUOTA | PROCESS_QUERY_LIMITED_INFORMATION, 0, p.pid);
            if !h.is_null() {
                if K32EmptyWorkingSet(h) != 0 {
                    trimmed += 1;
                }
                CloseHandle(h);
            }
        }
    }
    let _ = winrust_common::mem::purge_standby();
    let after = ram_status().avail_bytes;
    (trimmed, after.saturating_sub(before))
}

/// Purges the Windows standby memory list without emptying active app working sets (avoids Alt+Tab page-fault stutter).
pub fn purge_standby_only() -> (bool, u64) {
    let before = ram_status().avail_bytes;
    let ok = winrust_common::mem::purge_standby().is_ok();
    let after = ram_status().avail_bytes;
    (ok, after.saturating_sub(before))
}

fn current_foreground_app() -> (u32, String) {
    let mut pid = 0u32;
    unsafe {
        let fg = GetForegroundWindow();
        if !fg.is_null() {
            GetWindowThreadProcessId(fg, &mut pid);
        }
    }
    let exe = sleeper::process_exe_name(pid).unwrap_or_default();
    (pid, exe)
}

fn is_foreground_match(pid: u32, exe: &str, fg_pid: u32, fg_exe: &str) -> bool {
    pid == fg_pid || (!fg_exe.is_empty() && exe == fg_exe)
}

/// Immediately un-throttles boosted background apps when brought to the foreground via Alt+Tab,
/// and re-throttles them once another window takes focus. Returns true if any state changed.
pub fn sync_boost_foreground(session: &mut BoostSession, tracked: &mut HashMap<u32, SleepState>) -> bool {
    if !session.active || session.auto_eco_apps.is_empty() {
        return false;
    }
    let (fg_pid, fg_exe) = current_foreground_app();
    if fg_pid == session.last_fg_pid && fg_exe == session.last_fg_exe {
        return false;
    }
    session.last_fg_pid = fg_pid;
    session.last_fg_exe = fg_exe.clone();

    let mut changed = false;
    let boosted_pid = session.boosted_pid;
    for (pid, exe) in &session.auto_eco_apps {
        if Some(*pid) == boosted_pid {
            continue;
        }
        let in_front = is_foreground_match(*pid, exe, fg_pid, &fg_exe);
        match (in_front, tracked.get(pid).copied()) {
            (true, Some(SleepState::EcoMode)) => {
                if sleeper::set_eco_mode(*pid, false, tracked).is_ok() {
                    changed = true;
                }
            }
            (false, None) => {
                if sleeper::set_eco_mode(*pid, true, tracked).is_ok() {
                    changed = true;
                }
            }
            _ => {}
        }
    }
    changed
}

/// Enables Game Boost: saves power plan, switches to High Performance, purges standby cache (without
/// emptying app working sets), sets game priority, and manages background apps with instant Alt+Tab wake.
pub fn enable_boost(session: &mut BoostSession, game_pid: Option<u32>, tracked: &mut HashMap<u32, SleepState>) {
    if session.active {
        return;
    }
    session.previous_power_guid = active_power_guid();
    if let Some(ref prev) = session.previous_power_guid
        && !prev.eq_ignore_ascii_case(HIGH_PERF_GUID)
    {
        set_power_guid(HIGH_PERF_GUID);
    }

    let (purged, freed) = purge_standby_only();
    session.standby_purged = purged;
    session.last_freed_bytes = freed;

    if let Some(pid) = game_pid {
        set_process_priority(pid, HIGH_PRIORITY_CLASS);
        session.boosted_pid = Some(pid);
    }

    let (fg_pid, fg_exe) = current_foreground_app();
    session.last_fg_pid = fg_pid;
    session.last_fg_exe = fg_exe.clone();

    let procs = sleeper::list_processes(tracked);
    for p in procs {
        if p.protected || Some(p.pid) == game_pid {
            continue;
        }
        let lower = p.name.to_ascii_lowercase();
        if BOOST_ECO_TARGETS.contains(&lower.as_str()) && p.state == SleepState::Running {
            let in_front = is_foreground_match(p.pid, &lower, fg_pid, &fg_exe);
            if in_front || sleeper::set_eco_mode(p.pid, true, tracked).is_ok() {
                session.auto_eco_apps.push((p.pid, lower));
            }
        }
    }
    session.active = true;
}

/// Disables Game Boost and restores power plan, game priority, and background apps.
pub fn disable_boost(session: &mut BoostSession, tracked: &mut HashMap<u32, SleepState>) {
    if !session.active {
        return;
    }
    if let Some(pid) = session.boosted_pid.take() {
        set_process_priority(pid, NORMAL_PRIORITY_CLASS);
    }
    for (pid, _) in session.auto_eco_apps.drain(..) {
        if tracked.get(&pid).copied() == Some(SleepState::EcoMode) {
            let _ = sleeper::set_eco_mode(pid, false, tracked);
        }
    }
    if let Some(prev) = session.previous_power_guid.take() {
        set_power_guid(&prev);
    }
    session.last_fg_pid = 0;
    session.last_fg_exe.clear();
    session.standby_purged = false;
    session.active = false;
}

fn set_process_priority(pid: u32, class: u32) {
    unsafe {
        let h = OpenProcess(PROCESS_SET_INFORMATION, 0, pid);
        if !h.is_null() {
            let _ = SetPriorityClass(h, class);
            CloseHandle(h);
        }
    }
}

fn active_power_guid() -> Option<String> {
    let out = Command::new("powercfg")
        .args(["/getactivescheme"])
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    parse_powercfg_guid(&String::from_utf8_lossy(&out.stdout))
}

fn set_power_guid(guid: &str) {
    let _ = Command::new("powercfg")
        .args(["/setactive", guid])
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Extracts a 36-char GUID from `powercfg /getactivescheme` output.
pub fn parse_powercfg_guid(text: &str) -> Option<String> {
    for tok in text.split_whitespace() {
        let clean = tok.trim_matches(['(', ')', ':']);
        if clean.len() == 36 && clean.chars().filter(|&c| c == '-').count() == 4 {
            return Some(clean.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_powercfg_output() {
        let sample = "Power Scheme GUID: 381b4222-f694-41f0-9685-ff5bb260df2e  (Balanced)";
        assert_eq!(parse_powercfg_guid(sample).as_deref(), Some("381b4222-f694-41f0-9685-ff5bb260df2e"));
        assert_eq!(parse_powercfg_guid("no guid here"), None);
    }

    #[test]
    fn ram_status_reports_nonzero() {
        let r = ram_status();
        assert!(r.total_bytes > 0);
    }

    #[test]
    fn foreground_match_handles_multiprocess_apps() {
        assert!(is_foreground_match(123, "chrome.exe", 123, "chrome.exe"));
        // Renderer child PID differs from browser window PID, but shares executable name.
        assert!(is_foreground_match(456, "chrome.exe", 123, "chrome.exe"));
        assert!(!is_foreground_match(456, "chrome.exe", 789, "audition.exe"));
        assert!(!is_foreground_match(456, "chrome.exe", 789, ""));
    }
}
