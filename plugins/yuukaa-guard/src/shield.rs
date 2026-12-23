//! User-mode Real-Time Shield (`ReadDirectoryChangesW`), Game Auto-Pause,
//! Startup Persistence Guard, and Process Behavior Audit.

use std::{
    env, fs,
    path::{Path, PathBuf},
    ptr::null_mut,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, HWND, INVALID_HANDLE_VALUE, RECT},
    Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, GetMonitorInfoW},
    Storage::FileSystem::*,
    System::{
        Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS},
        IO::CancelIoEx,
        Registry::*,
        Threading::{GetCurrentProcessId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW},
    },
    UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId, PostMessageW},
};

use crate::{
    db::SignatureDb,
    scanner::{self, SigStatus, ThreatHit, ThreatLevel},
};

const SYSTEM_PROCESS_NAMES: &[&str] = &[
    "svchost.exe", "lsass.exe", "csrss.exe", "winlogon.exe", "services.exe",
    "smss.exe", "wininit.exe", "spoolsv.exe", "taskhostw.exe", "dwm.exe",
    "explorer.exe", "conhost.exe",
];

pub enum ShieldEvent {
    ThreatDetected(ThreatHit),
    ScannedOk(PathBuf),
}

pub struct SharedShieldState {
    pub db: Arc<SignatureDb>,
    pub exclusions: Vec<PathBuf>,
    pub auto_pause_game: bool,
}

pub struct ShieldController {
    pub active: bool,
    stop: Arc<AtomicBool>,
    dir_handles: Arc<Mutex<Vec<isize>>>,
    threads: Vec<JoinHandle<()>>,
    pub shared: Arc<Mutex<SharedShieldState>>,
}

impl ShieldController {
    pub fn new(db: Arc<SignatureDb>, exclusions: Vec<PathBuf>) -> Self {
        Self {
            active: false,
            stop: Arc::new(AtomicBool::new(false)),
            dir_handles: Arc::new(Mutex::new(Vec::new())),
            threads: Vec::new(),
            shared: Arc::new(Mutex::new(SharedShieldState {
                db,
                exclusions,
                auto_pause_game: true,
            })),
        }
    }

    pub fn update_db_and_exclusions(&self, db: Arc<SignatureDb>, exclusions: Vec<PathBuf>) {
        if let Ok(mut g) = self.shared.lock() {
            g.db = db;
            g.exclusions = exclusions;
        }
    }

    pub fn start(&mut self, notify_hwnd: HWND, msg_id: u32, tx: Sender<ShieldEvent>) {
        if self.active {
            return;
        }
        self.stop.store(false, Ordering::SeqCst);
        let roots = watcher_roots();
        for root in roots {
            let stop = self.stop.clone();
            let shared = self.shared.clone();
            let handles = self.dir_handles.clone();
            let tx_c = tx.clone();
            let hwnd_raw = notify_hwnd as isize;
            let h = thread::spawn(move || {
                watch_folder_loop(&root, stop, handles, shared, tx_c, hwnd_raw, msg_id);
            });
            self.threads.push(h);
        }
        self.active = true;
    }

    pub fn stop(&mut self) {
        if !self.active {
            return;
        }
        self.stop.store(true, Ordering::SeqCst);
        if let Ok(mut list) = self.dir_handles.lock() {
            for h_raw in list.drain(..) {
                unsafe {
                    let _ = CancelIoEx(h_raw as HANDLE, null_mut());
                }
            }
        }
        for jh in self.threads.drain(..) {
            let _ = jh.join();
        }
        self.active = false;
    }
}

impl Drop for ShieldController {
    fn drop(&mut self) {
        self.stop();
    }
}

fn watcher_roots() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(up) = env::var_os("USERPROFILE").map(PathBuf::from) {
        out.push(up.join("Downloads"));
        out.push(up.join("Desktop"));
    }
    if let Some(t) = env::var_os("TEMP").map(PathBuf::from) {
        out.push(t);
    }
    if let Some(ap) = env::var_os("APPDATA").map(PathBuf::from) {
        out.push(ap.join(r"Microsoft\Windows\Start Menu\Programs\Startup"));
    }
    out.into_iter().filter(|p| p.is_dir()).collect()
}

pub fn is_fullscreen_game_active() -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_null() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, &mut pid);
        if pid == 0 || pid == GetCurrentProcessId() {
            return false;
        }
        if let Some(exe) = proc_exe_path(pid) {
            let lower = exe.to_ascii_lowercase();
            if lower.ends_with("\\explorer.exe") || lower.ends_with("\\chrome.exe") || lower.ends_with("\\msedge.exe") {
                return false;
            }
        }
        let mut wr: RECT = std::mem::zeroed();
        if GetWindowRect(fg, &mut wr) == 0 {
            return false;
        }
        let mon = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
        if mon.is_null() {
            return false;
        }
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(mon, &mut mi) == 0 {
            return false;
        }
        (wr.right - wr.left) >= (mi.rcMonitor.right - mi.rcMonitor.left - 8)
            && (wr.bottom - wr.top) >= (mi.rcMonitor.bottom - mi.rcMonitor.top - 8)
    }
}

fn watch_folder_loop(
    root: &Path,
    stop: Arc<AtomicBool>,
    dir_handles: Arc<Mutex<Vec<isize>>>,
    shared: Arc<Mutex<SharedShieldState>>,
    tx: Sender<ShieldEvent>,
    hwnd_raw: isize,
    msg_id: u32,
) {
    let w_dir: Vec<u16> = root.to_string_lossy().encode_utf16().chain(Some(0)).collect();
    let hdir = unsafe {
        CreateFileW(
            w_dir.as_ptr(),
            FILE_LIST_DIRECTORY,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            null_mut(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            null_mut(),
        )
    };
    if hdir.is_null() || hdir == INVALID_HANDLE_VALUE {
        return;
    }
    if let Ok(mut list) = dir_handles.lock() {
        list.push(hdir as isize);
    }

    let mut buf = vec![0u32; 8192]; // 32 KB aligned buffer
    while !stop.load(Ordering::Relaxed) {
        let mut bytes = 0u32;
        let ok = unsafe {
            ReadDirectoryChangesW(
                hdir,
                buf.as_mut_ptr().cast(),
                (buf.len() * 4) as u32,
                1,
                FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE,
                &mut bytes,
                null_mut(),
                None,
            )
        };
        if ok == 0 || bytes == 0 || stop.load(Ordering::Relaxed) {
            break;
        }

        let mut off = 0usize;
        let byte_slice = unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const u8, bytes as usize) };
        let mut changed_paths = Vec::new();
        while off + 12 <= byte_slice.len() {
            let next = u32::from_le_bytes(byte_slice[off..off + 4].try_into().unwrap()) as usize;
            let action = u32::from_le_bytes(byte_slice[off + 4..off + 8].try_into().unwrap());
            let name_len = u32::from_le_bytes(byte_slice[off + 8..off + 12].try_into().unwrap()) as usize;
            let start = off + 12;
            let end = (start + name_len).min(byte_slice.len());
            if action != FILE_ACTION_REMOVED && start < end {
                let name_w: Vec<u16> = byte_slice[start..end]
                    .chunks_exact(2)
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .collect();
                let full = root.join(String::from_utf16_lossy(&name_w));
                if scanner::should_scan_extension(&full) && !changed_paths.contains(&full) {
                    changed_paths.push(full);
                }
            }
            if next == 0 {
                break;
            }
            off += next;
        }

        if changed_paths.is_empty() {
            continue;
        }
        // Let browser/installer finish flushing writes.
        thread::sleep(Duration::from_millis(300));
        if stop.load(Ordering::Relaxed) {
            break;
        }

        let (db, exclusions, auto_pause) = match shared.lock() {
            Ok(g) => (g.db.clone(), g.exclusions.clone(), g.auto_pause_game),
            Err(_) => continue,
        };
        if auto_pause && is_fullscreen_game_active() {
            // Defer heavy scan briefly while in fullscreen game.
            thread::sleep(Duration::from_millis(1200));
            if stop.load(Ordering::Relaxed) {
                break;
            }
        }

        for p in changed_paths {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            if let Some(hit) = scanner::scan_single_file(&p, &db, &exclusions) {
                let _ = tx.send(ShieldEvent::ThreatDetected(hit));
                unsafe { PostMessageW(hwnd_raw as HWND, msg_id, 0, 0) };
            } else if p.is_file() {
                let _ = tx.send(ShieldEvent::ScannedOk(p));
                unsafe { PostMessageW(hwnd_raw as HWND, msg_id, 0, 0) };
            }
        }
    }

    unsafe { CloseHandle(hdir) };
}

// ---------- Startup Persistence & Process Behavior Audit ----------

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn proc_exe_path(pid: u32) -> Option<String> {
    if pid <= 4 {
        return None;
    }
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut buf = [0u16; 520];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) != 0;
        CloseHandle(h);
        ok.then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }
}

/// Audits running processes for impersonation, missing-on-disk executables, or unsigned Temp binaries.
pub fn audit_running_processes(exclusions: &[PathBuf]) -> Vec<ThreatHit> {
    let mut hits = Vec::new();
    let windir = env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()).to_ascii_lowercase();
    let mut pids_names: Vec<(u32, u32, String)> = Vec::new();
    let mut name_by_pid = std::collections::HashMap::new();

    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap.is_null() || snap == INVALID_HANDLE_VALUE {
            return hits;
        }
        let mut pe: PROCESSENTRY32W = std::mem::zeroed();
        pe.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut pe) != 0;
        while ok {
            let len = pe.szExeFile.iter().position(|&c| c == 0).unwrap_or(pe.szExeFile.len());
            let name = String::from_utf16_lossy(&pe.szExeFile[..len]);
            name_by_pid.insert(pe.th32ProcessID, name.to_ascii_lowercase());
            pids_names.push((pe.th32ProcessID, pe.th32ParentProcessID, name));
            ok = Process32NextW(snap, &mut pe) != 0;
        }
        CloseHandle(snap);
    }

    for (pid, parent_pid, name) in pids_names {
        if pid <= 4 {
            continue;
        }
        let lower_name = name.to_ascii_lowercase();
        let parent_name = name_by_pid.get(&parent_pid).map(String::as_str);
        let exe_opt = proc_exe_path(pid);

        if let Some(ref exe) = exe_opt {
            let path = PathBuf::from(exe);
            if scanner::is_excluded(&path, exclusions) {
                continue;
            }
            let lower_exe = scanner::normalize_path_cmp(&path);
            let in_win = lower_exe.starts_with(&windir);

            if SYSTEM_PROCESS_NAMES.contains(&lower_name.as_str()) && !in_win {
                hits.push(ThreatHit {
                    level: ThreatLevel::Critical,
                    threat_name: format!("Process.Spoof.{name}"),
                    reason: format!("Running '{name}' PID {pid} outside Windows folder!"),
                    path,
                    pid: Some(pid),
                    sha256_hex: String::new(),
                    sig: SigStatus::Unknown,
                    can_quarantine: false,
                });
                continue;
            }

            if matches!(fs::metadata(&path), Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
                hits.push(ThreatHit {
                    level: ThreatLevel::Critical,
                    threat_name: "Process.DeletedFromDisk".into(),
                    reason: format!("PID {pid} ({name}) executable was deleted after launch"),
                    path,
                    pid: Some(pid),
                    sha256_hex: String::new(),
                    sig: SigStatus::Unknown,
                    can_quarantine: false,
                });
                continue;
            }

            if !in_win && (lower_exe.contains(r"\temp\") || lower_exe.contains(r"\users\public\")) {
                let sig = scanner::verify_signature(&path);
                if matches!(sig, SigStatus::Unsigned | SigStatus::Invalid) {
                    hits.push(ThreatHit {
                        level: if sig == SigStatus::Invalid { ThreatLevel::Critical } else { ThreatLevel::High },
                        threat_name: format!("Process.RiskyTempRun.{name}"),
                        reason: format!("Unsigned process running from Temp/Public (PID {pid})"),
                        path,
                        pid: Some(pid),
                        sha256_hex: String::new(),
                        sig,
                        can_quarantine: true,
                    });
                }
            }
        }

        if let ("svchost.exe", Some(par)) = (lower_name.as_str(), parent_name)
            && par != "services.exe"
        {
            hits.push(ThreatHit {
                level: ThreatLevel::Critical,
                threat_name: "Process.BadParent.svchost".into(),
                reason: format!("svchost.exe (PID {pid}) spawned by {par} instead of services.exe"),
                path: PathBuf::from(exe_opt.unwrap_or(name)),
                pid: Some(pid),
                sha256_hex: String::new(),
                sig: SigStatus::Unknown,
                can_quarantine: false,
            });
        }
    }
    hits
}

/// Inspects `Run` / `RunOnce` persistence entries for suspicious Temp/script commands.
pub fn audit_startup_persistence(exclusions: &[PathBuf]) -> Vec<ThreatHit> {
    let mut hits = Vec::new();
    let hives = [
        (HKEY_CURRENT_USER, r"Software\Microsoft\Windows\CurrentVersion\Run", "HKCU\\Run"),
        (HKEY_CURRENT_USER, r"Software\Microsoft\Windows\CurrentVersion\RunOnce", "HKCU\\RunOnce"),
        (HKEY_LOCAL_MACHINE, r"Software\Microsoft\Windows\CurrentVersion\Run", "HKLM\\Run"),
    ];

    for (root, subkey, label) in hives {
        unsafe {
            let mut hk: HKEY = null_mut();
            if RegOpenKeyExW(root, wide(subkey).as_ptr(), 0, KEY_READ, &mut hk) != 0 {
                continue;
            }
            let mut idx = 0u32;
            loop {
                let mut name_buf = [0u16; 256];
                let mut name_len = name_buf.len() as u32;
                let mut val_buf = [0u8; 2048];
                let mut val_len = val_buf.len() as u32;
                let mut ty = 0u32;
                let rc = RegEnumValueW(
                    hk,
                    idx,
                    name_buf.as_mut_ptr(),
                    &mut name_len,
                    null_mut(),
                    &mut ty,
                    val_buf.as_mut_ptr(),
                    &mut val_len,
                );
                if rc != 0 {
                    break;
                }
                idx += 1;
                if ty != REG_SZ && ty != REG_EXPAND_SZ {
                    continue;
                }
                let entry_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
                let w_slice: Vec<u16> = val_buf[..val_len as usize]
                    .chunks_exact(2)
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .take_while(|&c| c != 0)
                    .collect();
                let cmd = String::from_utf16_lossy(&w_slice);
                if let Some(reason) = classify_startup_command(&cmd, exclusions) {
                    let target = extract_command_path(&cmd);
                    hits.push(ThreatHit {
                        level: ThreatLevel::High,
                        threat_name: format!("Startup.Suspicious ({label}\\{entry_name})"),
                        reason,
                        path: target.clone(),
                        pid: None,
                        sha256_hex: String::new(),
                        sig: if target.is_file() { scanner::verify_signature(&target) } else { SigStatus::Unknown },
                        can_quarantine: target.is_file(),
                    });
                }
            }
            RegCloseKey(hk);
        }
    }
    hits
}

pub fn extract_command_path(cmd: &str) -> PathBuf {
    let trimmed = cmd.trim();
    if let Some(rest) = trimmed.strip_prefix('"')
        && let Some(end) = rest.find('"')
    {
        return PathBuf::from(&rest[..end]);
    }
    PathBuf::from(trimmed.split_whitespace().next().unwrap_or(trimmed))
}

pub fn classify_startup_command(cmd: &str, exclusions: &[PathBuf]) -> Option<String> {
    let target = extract_command_path(cmd);
    if scanner::is_excluded(&target, exclusions) {
        return None;
    }
    let lower = cmd.to_ascii_lowercase();
    if lower.contains("powershell") && (lower.contains("-enc") || lower.contains("-w hidden") || lower.contains("frombase64")) {
        return Some("Hidden/encoded PowerShell autorun persistence".into());
    }
    if lower.contains("mshta ") && (lower.contains("http") || lower.contains("vbscript")) {
        return Some("MSHTA script persistence at Windows startup".into());
    }
    if lower.contains(r"\temp\") || lower.contains(r"\users\public\") || lower.contains(r"\$recycle.bin\") {
        return Some(format!("Startup entry runs from risky path: {}", target.display()));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_malicious_startup_commands_and_allows_normal_apps() {
        assert!(classify_startup_command(r#"powershell.exe -w hidden -EncodedCommand AAAA"#, &[]).is_some());
        assert!(classify_startup_command(r#""C:\Users\azis\AppData\Local\Temp\miner.exe" --silent"#, &[]).is_some());
        assert!(classify_startup_command(r#""C:\Program Files\WinRust\rs-launcher.exe" --tray"#, &[]).is_none());
    }
}
