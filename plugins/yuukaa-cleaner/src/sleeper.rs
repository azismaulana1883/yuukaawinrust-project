//! App Sleeper: lists active processes, applies Windows Eco Mode (EcoQoS) or safe Suspend/Resume.
use std::collections::HashMap;
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE},
    System::{
        Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS},
        ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        Threading::*,
    },
};

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtSuspendProcess(process_handle: HANDLE) -> i32;
    fn NtResumeProcess(process_handle: HANDLE) -> i32;
}

/// Sleep state tracked by YuukaaCleaner for each PID.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SleepState {
    Running,
    EcoMode,
    Suspended,
}

impl SleepState {
    pub fn label(self) -> &'static str {
        match self {
            SleepState::Running => "Running",
            SleepState::EcoMode => "Eco Mode",
            SleepState::Suspended => "Suspended",
        }
    }
}

/// Snapshot row for a running Windows process.
#[derive(Clone, Debug)]
pub struct ProcessEntry {
    pub pid: u32,
    pub name: String,
    pub ram_bytes: u64,
    pub state: SleepState,
    pub protected: bool,
}

/// Critical Windows & shell processes that must never be suspended or throttled.
const PROTECTED_PROCS: &[&str] = &[
    "system",
    "registry",
    "smss.exe",
    "csrss.exe",
    "wininit.exe",
    "winlogon.exe",
    "services.exe",
    "lsass.exe",
    "svchost.exe",
    "dwm.exe",
    "explorer.exe",
    "audiodg.exe",
    "fontdrvhost.exe",
    "sihost.exe",
    "ctfmon.exe",
    "msmpeng.exe",
    "securityhealthservice.exe",
    "topbar.exe",
    "reshell.exe",
    "rs-shell.exe",
    "yuukaacleaner.exe",
];

/// Returns true if a process must never be suspended/throttled.
pub fn is_protected_process(name: &str, pid: u32, self_pid: u32) -> bool {
    if pid <= 4 || pid == self_pid {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    PROTECTED_PROCS.contains(&lower.as_str())
}

/// Lists active processes sorted by RAM usage (largest first), preserving tracked sleep states.
pub fn list_processes(tracked: &HashMap<u32, SleepState>) -> Vec<ProcessEntry> {
    let self_pid = std::process::id();
    let mut out = vec![];
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap.is_null() || snap == INVALID_HANDLE_VALUE {
            return out;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut e) != 0;
        while ok {
            let pid = e.th32ProcessID;
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            let name = String::from_utf16_lossy(&e.szExeFile[..len]);
            let protected = is_protected_process(&name, pid, self_pid);
            let ram_bytes = query_working_set(pid);
            if ram_bytes > 0 {
                let state = tracked.get(&pid).copied().unwrap_or(SleepState::Running);
                out.push(ProcessEntry { pid, name, ram_bytes, state, protected });
            }
            ok = Process32NextW(snap, &mut e) != 0;
        }
        CloseHandle(snap);
    }
    out.sort_by(|a, b| b.ram_bytes.cmp(&a.ram_bytes));
    out
}

fn query_working_set(pid: u32) -> u64 {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, 0, pid);
        if h.is_null() {
            return 0;
        }
        let mut pmc: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        pmc.cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        let ok = K32GetProcessMemoryInfo(h, &mut pmc, pmc.cb) != 0;
        CloseHandle(h);
        if ok { pmc.WorkingSetSize as u64 } else { 0 }
    }
}

/// Returns the lowercased executable file name (e.g. `chrome.exe`) for a PID without snapshotting all processes.
pub fn process_exe_name(pid: u32) -> Option<String> {
    if pid <= 4 {
        return None;
    }
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut buf = [0u16; 260];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) != 0;
        CloseHandle(h);
        if !ok || len == 0 {
            return None;
        }
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        let name = full.rsplit(['\\', '/']).next().unwrap_or(&full);
        Some(name.to_ascii_lowercase())
    }
}

fn should_track_throttle(power_ok: bool, prio_ok: bool) -> bool {
    power_ok || prio_ok
}

/// Applies or removes Windows Eco Mode (EcoQoS + Below Normal priority).
pub fn set_eco_mode(pid: u32, enable: bool, tracked: &mut HashMap<u32, SleepState>) -> Result<(), String> {
    if is_protected_process("", pid, std::process::id()) {
        return Err("Protected process".into());
    }
    unsafe {
        let h = OpenProcess(PROCESS_SET_INFORMATION, 0, pid);
        if h.is_null() {
            return Err("Access denied (try running as Administrator for elevated apps)".into());
        }
        // Explicitly set StateMask = 0 when disabling so Windows 11 hybrid CPUs lift EcoQoS immediately.
        let state = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            StateMask: if enable { PROCESS_POWER_THROTTLING_EXECUTION_SPEED } else { 0 },
        };
        let power_ok = SetProcessInformation(
            h,
            ProcessPowerThrottling,
            (&state as *const PROCESS_POWER_THROTTLING_STATE).cast(),
            size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        ) != 0;
        let prio = if enable { BELOW_NORMAL_PRIORITY_CLASS } else { NORMAL_PRIORITY_CLASS };
        let prio_ok = SetPriorityClass(h, prio) != 0;
        CloseHandle(h);
        if !should_track_throttle(power_ok, prio_ok) {
            return Err("SetProcessInformation and SetPriorityClass failed".into());
        }
    }
    if enable {
        tracked.insert(pid, SleepState::EcoMode);
    } else {
        tracked.remove(&pid);
    }
    Ok(())
}

/// Suspends or resumes a non-protected process using `NtSuspendProcess` / `NtResumeProcess`.
pub fn set_suspended(pid: u32, suspend: bool, name: &str, tracked: &mut HashMap<u32, SleepState>) -> Result<(), String> {
    if suspend && is_protected_process(name, pid, std::process::id()) {
        return Err("Cannot suspend protected system process".into());
    }
    unsafe {
        let h = OpenProcess(PROCESS_SUSPEND_RESUME, 0, pid);
        if h.is_null() {
            return Err("Access denied (try Administrator for elevated apps)".into());
        }
        let status = if suspend { NtSuspendProcess(h) } else { NtResumeProcess(h) };
        CloseHandle(h);
        if status < 0 {
            return Err(format!("NTSTATUS 0x{status:08X}"));
        }
    }
    if suspend {
        tracked.insert(pid, SleepState::Suspended);
    } else {
        tracked.remove(&pid);
    }
    Ok(())
}

/// Wakes up a single PID regardless of whether it was EcoMode or Suspended.
pub fn wake_pid(pid: u32, tracked: &mut HashMap<u32, SleepState>) {
    match tracked.get(&pid).copied() {
        Some(SleepState::Suspended) => {
            let _ = set_suspended(pid, false, "", tracked);
        }
        Some(SleepState::EcoMode) => {
            let _ = set_eco_mode(pid, false, tracked);
        }
        _ => {}
    }
}

/// Wakes up all processes tracked by YuukaaCleaner (also called on exit).
pub fn wake_all(tracked: &mut HashMap<u32, SleepState>) -> usize {
    let pids: Vec<u32> = tracked.keys().copied().collect();
    let count = pids.len();
    for pid in pids {
        wake_pid(pid, tracked);
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn critical_processes_are_always_protected() {
        assert!(is_protected_process("csrss.exe", 500, 9999));
        assert!(is_protected_process("Explorer.EXE", 1200, 9999));
        assert!(is_protected_process("lsass.exe", 800, 9999));
        assert!(is_protected_process("YuukaaCleaner.exe", 9999, 9999));
        assert!(is_protected_process("anything.exe", 4, 9999));
        assert!(!is_protected_process("chrome.exe", 4321, 9999));
    }

    #[test]
    fn throttle_tracking_accepts_priority_fallback() {
        assert!(should_track_throttle(true, true));
        assert!(should_track_throttle(false, true));
        assert!(should_track_throttle(true, false));
        assert!(!should_track_throttle(false, false));
    }
}
