#![cfg_attr(not(test), windows_subsystem = "windows")]
//! YuukaaGuard — Lightweight Native Rust Security Scanner, Virus DB Indexer & Real-Time Shield.
//! Created by Azis Maulana (Yuukaa Developer).

mod db;
mod scanner;
mod shield;

use std::{
    ffi::c_void,
    path::PathBuf,
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
};
use windows_sys::Win32::{
    Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::{Dwm::DwmSetWindowAttribute, Gdi::*},
    System::{
        Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize},
        DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard},
        LibraryLoader::GetModuleHandleW,
        Memory::{GlobalLock, GlobalUnlock},
    },
    UI::{
        Controls::Dialogs::{GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW},
        HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext},
        Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent},
        Shell::{NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW},
        WindowsAndMessaging::*,
    },
};
use windows_sys::core::GUID;

use db::SignatureDb;
use scanner::{QuarantineItem, ScanProgress, ThreatHit};
use shield::{ShieldController, ShieldEvent};

const WM_WORKER_DONE: u32 = WM_APP + 1;
const WM_TRAY: u32 = WM_APP + 2;
const WM_SHIELD_EVENT: u32 = WM_APP + 3;
const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_ANIM: usize = 1;

const IDM_OPEN: usize = 2101;
const IDM_QUICK_SCAN: usize = 2102;
const IDM_SHIELD: usize = 2103;
const IDM_EXIT: usize = 2104;

// Utilitarian dark slate palette (BGR for Win32 COLORREF: 0x00BBGGRR).
const C_BG: COLORREF = 0x00181311;
const C_SURFACE: COLORREF = 0x00221B18;
const C_ROW_ALT: COLORREF = 0x001D1714;
const C_HOVER: COLORREF = 0x002B231E;
const C_SEL: COLORREF = 0x003D2B1F;
const C_BORDER: COLORREF = 0x003A2F2A;
const C_TEXT: COLORREF = 0x00EFE9E6;
const C_MUTED: COLORREF = 0x00A7938B;
const C_ACCENT: COLORREF = 0x00F6823B;
const C_GREEN: COLORREF = 0x005EC522;
const C_AMBER: COLORREF = 0x000B9EF5;
const C_RED: COLORREF = 0x004444EF;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Scanner,
    Shield,
    Quarantine,
    Database,
    About,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ActionId {
    TabScanner,
    TabShield,
    TabQuarantine,
    TabDatabase,
    TabAbout,
    QuickScan,
    QuickDriveScan,
    DeepFullScan,
    SelectScanDrive(Option<char>),
    ScanFolder,
    ScanFile,
    StopScan,
    QuarantineSelected,
    ClearHits,
    ToggleShield,
    ToggleAutoPause,
    AuditSystem,
    AddExclusionFolder,
    AddGameExclusions,
    RemoveExclusion,
    RefreshQuarantine,
    RestoreQuarantine,
    DeleteQuarantine,
    SyncPublicFeeds,
    SyncMalwareBazaar,
    ImportLocalDb,
    SyncClamAvOfficial,
    SaveAuthKeyClipboard,
}

#[derive(Clone)]
struct HitBox {
    rect: RECT,
    action: ActionId,
}

enum WorkerMsg {
    ScanProg(ScanProgress),
    ScanDone(ScanProgress),
    SingleFileDone(PathBuf, Option<ThreatHit>),
    AuditDone(Vec<ThreatHit>, usize, usize),
    DbUpdated(Result<db::DbStats, String>),
}

struct AppState {
    hwnd: HWND,
    dpi: u32,
    tab: Tab,
    db: Arc<SignatureDb>,
    shield: ShieldController,
    drives: Vec<char>,
    selected_drive: Option<char>,
    exclusions: Vec<PathBuf>,
    selected_excl_idx: Option<usize>,
    hits: Vec<ThreatHit>,
    selected_hit_idx: Option<usize>,
    quarantine: Vec<QuarantineItem>,
    selected_q_idx: Option<usize>,
    scanned_count: u64,
    skipped_dirs: u64,
    scan_current_path: String,
    scroll_y: i32,
    scanning: bool,
    busy: bool,
    anim_tick: usize,
    cancel_flag: Arc<AtomicBool>,
    status: String,
    has_auth_key: bool,
    shield_checked_count: u64,
    last_shield_file: String,
    hit_boxes: Vec<HitBox>,
    row_rects: Vec<(RECT, usize)>,
    hover_action: Option<ActionId>,
    tx: Sender<WorkerMsg>,
    rx: Receiver<WorkerMsg>,
    shield_tx: Sender<ShieldEvent>,
    shield_rx: Receiver<ShieldEvent>,
}

impl AppState {
    fn new(hwnd: HWND) -> Self {
        let (tx, rx) = mpsc::channel();
        let (shield_tx, shield_rx) = mpsc::channel();
        let db = Arc::new(SignatureDb::load(&db::default_db_path()));
        let exclusions = scanner::load_exclusions();
        let quarantine = scanner::list_quarantine();
        let shield = ShieldController::new(db.clone(), exclusions.clone());
        let has_auth_key = db::load_auth_key().is_some();
        let drives = scanner::list_scan_drives();
        let selected_drive = drives.first().copied();

        Self {
            hwnd,
            dpi: 96,
            tab: Tab::Scanner,
            db,
            shield,
            drives,
            selected_drive,
            exclusions,
            selected_excl_idx: None,
            hits: Vec::new(),
            selected_hit_idx: None,
            quarantine,
            selected_q_idx: None,
            scanned_count: 0,
            skipped_dirs: 0,
            scan_current_path: String::new(),
            scroll_y: 0,
            scanning: false,
            busy: false,
            anim_tick: 0,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            status: "Ready — Choose Quick Scan, select a disk (C:/G:/ALL) for Deep Full Scan, or sync Virus DB.".into(),
            has_auth_key,
            shield_checked_count: 0,
            last_shield_file: String::new(),
            hit_boxes: Vec::new(),
            row_rects: Vec::new(),
            hover_action: None,
            tx,
            rx,
            shield_tx,
            shield_rx,
        }
    }

    fn s(&self, px: i32) -> i32 {
        (px * self.dpi as i32) / 96
    }

    fn sync_shield_state(&self) {
        self.shield.update_db_and_exclusions(self.db.clone(), self.exclusions.clone());
    }

    fn trigger(&mut self, action: ActionId) {
        match action {
            ActionId::TabScanner => {
                self.tab = Tab::Scanner;
                self.scroll_y = 0;
                self.drives = scanner::list_scan_drives();
            }
            ActionId::TabShield => {
                self.tab = Tab::Shield;
                self.scroll_y = 0;
            }
            ActionId::TabQuarantine => {
                self.tab = Tab::Quarantine;
                self.scroll_y = 0;
                self.quarantine = scanner::list_quarantine();
            }
            ActionId::TabDatabase => {
                self.tab = Tab::Database;
                self.scroll_y = 0;
            }
            ActionId::TabAbout => {
                self.tab = Tab::About;
                self.scroll_y = 0;
            }

            ActionId::SelectScanDrive(d) if !self.scanning => {
                self.selected_drive = d;
                self.status = match d {
                    Some(ch) => format!("Selected disk {ch}: — click Quick Drive or Deep Full Scan."),
                    None => "Selected ALL disks — click Quick Drive or Deep Full Scan.".into(),
                };
            }
            ActionId::QuickScan if !self.scanning && !self.busy => {
                let roots = scanner::quick_scan_roots();
                self.start_folder_scan(roots, false, "Quick Scan (Temp, Downloads, Desktop, Startup)");
            }
            ActionId::QuickDriveScan if !self.scanning && !self.busy => {
                self.drives = scanner::list_scan_drives();
                let roots = scanner::drive_quick_roots(self.selected_drive, &self.drives);
                let tag = self.selected_drive.map_or_else(|| "ALL drives".into(), |c| format!("{c}:"));
                self.start_folder_scan(roots, false, &format!("Quick Drive Scan ({tag})"));
            }
            ActionId::DeepFullScan if !self.scanning && !self.busy => {
                self.drives = scanner::list_scan_drives();
                let roots = scanner::drive_deep_roots(self.selected_drive, &self.drives);
                let tag = self.selected_drive.map_or_else(|| "ALL drives".into(), |c| format!("{c}:"));
                self.start_folder_scan(roots, true, &format!("Deep Full Scan ({tag})"));
            }
            ActionId::ScanFolder if !self.scanning && !self.busy => {
                if let Some(dir) = pick_folder_dialog(self.hwnd, "Select Folder to Scan") {
                    let lbl = format!("Deep Folder Scan ({})", dir.display());
                    self.start_folder_scan(vec![dir], true, &lbl);
                }
            }
            ActionId::ScanFile if !self.scanning && !self.busy => {
                let hwnd = self.hwnd;
                if let Some(file) = winrust_picker::choose(hwnd, "All Files (*.*)|*.*", || {
                    open_file_dialog(hwnd, "All Files (*.*)\0*.*\0\0")
                }) {
                    self.busy = true;
                    self.scanning = true;
                    self.status = format!("Scanning file {}...", file.display());
                    let db = self.db.clone();
                    let excl = self.exclusions.clone();
                    let tx = self.tx.clone();
                    let h_raw = self.hwnd as isize;
                    thread::spawn(move || {
                        let hit = scanner::scan_single_file(&file, &db, &excl);
                        let _ = tx.send(WorkerMsg::SingleFileDone(file, hit));
                        unsafe { PostMessageW(h_raw as HWND, WM_WORKER_DONE, 0, 0) };
                    });
                }
            }
            ActionId::StopScan => {
                self.cancel_flag.store(true, Ordering::SeqCst);
                self.status = "Stopping scan...".into();
            }
            ActionId::QuarantineSelected => {
                if let Some(idx) = self.selected_hit_idx
                    && let Some(hit) = self.hits.get(idx).cloned()
                {
                    match scanner::quarantine_file(&hit) {
                        Ok(id) => {
                            self.hits.remove(idx);
                            self.selected_hit_idx = None;
                            self.quarantine = scanner::list_quarantine();
                            self.status = format!("Quarantined '{}' safely ({id}).", hit.threat_name);
                        }
                        Err(e) => self.status = e,
                    }
                } else {
                    self.status = "Select a detected item from the list first.".into();
                }
            }
            ActionId::ClearHits => {
                self.hits.clear();
                self.selected_hit_idx = None;
                self.status = "Cleared detection list.".into();
            }

            ActionId::ToggleShield => {
                if self.shield.active {
                    self.shield.stop();
                    self.status = "Live Folder Shield OFF.".into();
                } else {
                    let tx = self.shield_tx.clone();
                    self.shield.start(self.hwnd, WM_SHIELD_EVENT, tx);
                    self.status = "Live Folder Shield ON — watching Downloads, Temp, Desktop & Startup.".into();
                }
            }
            ActionId::ToggleAutoPause => {
                if let Ok(mut g) = self.shield.shared.lock() {
                    g.auto_pause_game = !g.auto_pause_game;
                    self.status = format!(
                        "Game Auto-Pause during fullscreen gameplay: {}",
                        if g.auto_pause_game { "ON" } else { "OFF" }
                    );
                }
            }
            ActionId::AuditSystem if !self.scanning && !self.busy => {
                self.busy = true;
                self.status = "Auditing running processes & Windows startup persistence...".into();
                let excl = self.exclusions.clone();
                let tx = self.tx.clone();
                let h_raw = self.hwnd as isize;
                thread::spawn(move || {
                    let p_hits = shield::audit_running_processes(&excl);
                    let s_hits = shield::audit_startup_persistence(&excl);
                    let p_cnt = p_hits.len();
                    let s_cnt = s_hits.len();
                    let mut all = p_hits;
                    all.extend(s_hits);
                    let _ = tx.send(WorkerMsg::AuditDone(all, p_cnt, s_cnt));
                    unsafe { PostMessageW(h_raw as HWND, WM_WORKER_DONE, 0, 0) };
                });
            }
            ActionId::AddExclusionFolder => {
                if let Some(dir) = pick_folder_dialog(self.hwnd, "Select Folder to Exclude from Scans") {
                    self.exclusions = scanner::add_exclusion(&dir);
                    self.sync_shield_state();
                    self.status = format!("Excluded folder: {}", dir.display());
                }
            }
            ActionId::AddGameExclusions => {
                let dirs = scanner::discover_game_folders();
                let mut added = 0usize;
                for d in &dirs {
                    let before = self.exclusions.len();
                    self.exclusions = scanner::add_exclusion(d);
                    if self.exclusions.len() > before {
                        added += 1;
                    }
                }
                self.sync_shield_state();
                self.status = if dirs.is_empty() {
                    "No standard game library folders found automatically (use Exclude Folder to add yours).".into()
                } else {
                    format!("Added {added} new game library folder exclusions ({} total detected).", dirs.len())
                };
            }
            ActionId::RemoveExclusion => {
                if let Some(idx) = self.selected_excl_idx
                    && idx < self.exclusions.len()
                {
                    let removed = self.exclusions.remove(idx);
                    self.selected_excl_idx = None;
                    let _ = scanner::save_exclusions(&self.exclusions);
                    self.sync_shield_state();
                    self.status = format!("Removed exclusion: {}", removed.display());
                }
            }

            ActionId::RefreshQuarantine => {
                self.quarantine = scanner::list_quarantine();
                self.status = format!("{} quarantined items.", self.quarantine.len());
            }
            ActionId::RestoreQuarantine => {
                if let Some(idx) = self.selected_q_idx
                    && let Some(item) = self.quarantine.get(idx).cloned()
                {
                    match scanner::restore_quarantine(&item) {
                        Ok(excl) => {
                            self.exclusions = excl;
                            self.sync_shield_state();
                            self.quarantine = scanner::list_quarantine();
                            self.selected_q_idx = None;
                            self.status = format!("Restored '{}' and added to exclusions.", item.original_path.display());
                        }
                        Err(e) => self.status = format!("Restore failed: {e}"),
                    }
                }
            }
            ActionId::DeleteQuarantine => {
                if let Some(idx) = self.selected_q_idx
                    && let Some(item) = self.quarantine.get(idx).cloned()
                {
                    scanner::delete_quarantine(&item);
                    self.quarantine = scanner::list_quarantine();
                    self.selected_q_idx = None;
                    self.status = format!("Permanently deleted quarantined '{}'.", item.threat_name);
                }
            }

            ActionId::SyncPublicFeeds if !self.busy && !self.scanning => {
                self.busy = true;
                self.status = "Downloading free TweetFeed Year SHA-256 + ThreatView MD5 feeds...".into();
                let tx = self.tx.clone();
                let h_raw = self.hwnd as isize;
                thread::spawn(move || {
                    let res = db::sync_public_feeds(&db::default_db_path(), true);
                    let _ = tx.send(WorkerMsg::DbUpdated(res));
                    unsafe { PostMessageW(h_raw as HWND, WM_WORKER_DONE, 0, 0) };
                });
            }
            ActionId::SyncMalwareBazaar if !self.busy && !self.scanning => {
                self.busy = true;
                self.status = "Syncing MalwareBazaar SHA-256 API...".into();
                let tx = self.tx.clone();
                let h_raw = self.hwnd as isize;
                thread::spawn(move || {
                    let res = db::sync_malwarebazaar(&db::default_db_path());
                    let _ = tx.send(WorkerMsg::DbUpdated(res));
                    unsafe { PostMessageW(h_raw as HWND, WM_WORKER_DONE, 0, 0) };
                });
            }
            ActionId::SyncClamAvOfficial if !self.busy && !self.scanning => {
                self.busy = true;
                self.status = "Running official ClamAV freshclam (when installed) & indexing CVD...".into();
                let tx = self.tx.clone();
                let h_raw = self.hwnd as isize;
                thread::spawn(move || {
                    let res = db::sync_clamav_official(&db::default_db_path());
                    let _ = tx.send(WorkerMsg::DbUpdated(res));
                    unsafe { PostMessageW(h_raw as HWND, WM_WORKER_DONE, 0, 0) };
                });
            }
            ActionId::ImportLocalDb if !self.busy && !self.scanning => {
                let hwnd = self.hwnd;
                let spec = "Signature DB (*.cvd;*.cld;*.hsb;*.hdb;*.mdb;*.txt;*.csv;*.json)|*.cvd;*.cld;*.hsb;*.hdb;*.mdb;*.txt;*.csv;*.json|All Files (*.*)|*.*";
                if let Some(file) = winrust_picker::choose(hwnd, spec, || {
                    open_file_dialog(hwnd, "Signature DB (*.cvd;*.hsb;*.hdb;*.mdb;*.txt;*.csv;*.json)\0*.cvd;*.cld;*.hsb;*.hdb;*.mdb;*.txt;*.csv;*.json\0All Files (*.*)\0*.*\0\0")
                }) {
                    self.busy = true;
                    self.status = format!("Indexing signatures from {} into yuukaadb.bin...", file.display());
                    let tx = self.tx.clone();
                    let h_raw = self.hwnd as isize;
                    thread::spawn(move || {
                        let res = db::import_signature_file(&file, &db::default_db_path(), true);
                        let _ = tx.send(WorkerMsg::DbUpdated(res));
                        unsafe { PostMessageW(h_raw as HWND, WM_WORKER_DONE, 0, 0) };
                    });
                }
            }
            ActionId::SaveAuthKeyClipboard => {
                if let Some(clip) = read_clipboard_text(self.hwnd) {
                    let trimmed = clip.trim();
                    if trimmed.len() >= 12 && trimmed.len() <= 128 && !trimmed.contains(' ') {
                        match db::save_auth_key(trimmed) {
                            Ok(()) => {
                                self.has_auth_key = true;
                                self.status = "Saved MalwareBazaar Auth-Key from clipboard.".into();
                            }
                            Err(e) => self.status = format!("Save Auth-Key failed: {e}"),
                        }
                    } else {
                        self.status = "Clipboard text does not look like a MalwareBazaar Auth-Key (copy key first).".into();
                    }
                } else {
                    self.status = "Clipboard is empty — copy your free abuse.ch Auth-Key first.".into();
                }
            }
            _ => {}
        }
        unsafe { InvalidateRect(self.hwnd, null(), 0) };
    }

    fn start_folder_scan(&mut self, roots: Vec<PathBuf>, deep_mode: bool, label: &str) {
        self.scanning = true;
        self.busy = true;
        if unsafe { IsWindowVisible(self.hwnd) != 0 } {
            unsafe { SetTimer(self.hwnd, TIMER_ANIM, 150, None) };
        }
        self.hits.clear();
        self.selected_hit_idx = None;
        self.scroll_y = 0;
        self.scanned_count = 0;
        self.skipped_dirs = 0;
        self.scan_current_path.clear();
        self.cancel_flag.store(false, Ordering::SeqCst);
        self.status = format!("Starting {label}...");

        let db = self.db.clone();
        let excl = self.exclusions.clone();
        let cancel = self.cancel_flag.clone();
        let tx = self.tx.clone();
        let h_raw = self.hwnd as isize;
        thread::spawn(move || {
            let final_prog = scanner::scan_folders(&roots, deep_mode, &db, &excl, &cancel, |p| {
                let _ = tx.send(WorkerMsg::ScanProg(p.clone()));
                unsafe { PostMessageW(h_raw as HWND, WM_WORKER_DONE, 0, 0) };
            });
            let _ = tx.send(WorkerMsg::ScanDone(final_prog));
            unsafe { PostMessageW(h_raw as HWND, WM_WORKER_DONE, 0, 0) };
        });
    }

    fn poll_worker(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                WorkerMsg::ScanProg(p) => {
                    self.scanned_count = p.scanned_files;
                    self.skipped_dirs = p.skipped_dirs;
                    self.scan_current_path = p.current_path;
                    self.hits = p.hits;
                    self.status = format!("Scanning [{} files] {}", p.scanned_files, self.scan_current_path);
                }
                WorkerMsg::ScanDone(p) => {
                    self.scanning = false;
                    self.busy = false;
                    unsafe { KillTimer(self.hwnd, TIMER_ANIM) };
                    self.scanned_count = p.scanned_files;
                    self.skipped_dirs = p.skipped_dirs;
                    self.scan_current_path.clear();
                    self.hits = p.hits;
                    self.status = if self.hits.is_empty() {
                        format!("Scan complete — {} files checked ({} protected dirs skipped), 0 threats found.", self.scanned_count, self.skipped_dirs)
                    } else {
                        format!("Scan complete — {} files checked, {} suspicious/threat item(s) found!", self.scanned_count, self.hits.len())
                    };
                }
                WorkerMsg::SingleFileDone(file, hit) => {
                    self.scanning = false;
                    self.busy = false;
                    unsafe { KillTimer(self.hwnd, TIMER_ANIM) };
                    self.scanned_count = 1;
                    self.hits.clear();
                    if let Some(h) = hit {
                        self.status = format!("THREAT DETECTED in {}: {}", file.display(), h.threat_name);
                        self.hits.push(h);
                    } else {
                        self.status = format!("Clean — no threats found in {}.", file.display());
                    }
                }
                WorkerMsg::AuditDone(found, p_cnt, s_cnt) => {
                    self.busy = false;
                    self.tab = Tab::Scanner;
                    self.hits = found;
                    self.selected_hit_idx = None;
                    self.status = if self.hits.is_empty() {
                        "Process & Startup Audit clean — 0 suspicious entries.".into()
                    } else {
                        format!("Audit found {} alerts ({p_cnt} process, {s_cnt} startup).", self.hits.len())
                    };
                }
                WorkerMsg::DbUpdated(res) => {
                    self.busy = false;
                    match res {
                        Ok(stats) => {
                            let loaded = Arc::new(SignatureDb::load(&db::default_db_path()));
                            self.db = loaded;
                            self.sync_shield_state();
                            self.status = format!("Virus DB updated: {} signatures ready ({}).", stats.total_signatures(), stats.source_note);
                        }
                        Err(e) => self.status = format!("DB update note: {e}"),
                    }
                }
            }
        }
    }

    fn poll_shield(&mut self) {
        while let Ok(ev) = self.shield_rx.try_recv() {
            match ev {
                ShieldEvent::ThreatDetected(hit) => {
                    self.status = format!("SHIELD ALERT: {} ({})", hit.threat_name, hit.path.display());
                    if !self.hits.iter().any(|h| h.path == hit.path) {
                        self.hits.insert(0, hit);
                    }
                    self.tab = Tab::Scanner;
                }
                ShieldEvent::ScannedOk(p) => {
                    self.shield_checked_count += 1;
                    self.last_shield_file = p.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
                }
            }
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    if bytes as f64 >= MB {
        format!("{:.2} MB", bytes as f64 / MB)
    } else if bytes as f64 >= KB {
        format!("{:.0} KB", bytes as f64 / KB)
    } else {
        format!("{bytes} B")
    }
}

fn open_file_dialog(hwnd: HWND, filter: &str) -> Option<PathBuf> {
    let mut buf = [0u16; 520];
    let f_w: Vec<u16> = filter.encode_utf16().collect();
    let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    ofn.lStructSize = size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = hwnd;
    ofn.lpstrFilter = f_w.as_ptr();
    ofn.lpstrFile = buf.as_mut_ptr();
    ofn.nMaxFile = buf.len() as u32;
    ofn.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
    if unsafe { GetOpenFileNameW(&mut ofn) } == 0 {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..len])))
}

/// Modern COM `IFileOpenDialog` (`FOS_PICKFOLDERS`) folder chooser with exact verified vtable offsets.
fn pick_folder_dialog(hwnd: HWND, title: &str) -> Option<PathBuf> {
    const CLSID_FILE_OPEN_DIALOG: GUID = GUID::from_u128(0xDC1C5A9C_E88A_4DDE_A5A1_60F82A20AEF7);
    const IID_IFILE_OPEN_DIALOG: GUID = GUID::from_u128(0xD57C7288_D4AD_4768_BE02_9D969532D960);
    const FOS_PICKFOLDERS: u32 = 0x20;
    const FOS_FORCEFILESYSTEM: u32 = 0x40;
    const FOS_NOCHANGEDIR: u32 = 0x08;
    const SIGDN_FILESYSPATH: u32 = 0x8005_8000;

    unsafe {
        let mut dlg: *mut c_void = null_mut();
        let hr = CoCreateInstance(&CLSID_FILE_OPEN_DIALOG, null_mut(), CLSCTX_INPROC_SERVER, &IID_IFILE_OPEN_DIALOG, &mut dlg);
        if hr < 0 || dlg.is_null() {
            return None;
        }
        let vt = *(dlg as *const *const usize);
        let release_dlg: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute_copy(&*vt.add(2));
        let show: unsafe extern "system" fn(*mut c_void, HWND) -> i32 = std::mem::transmute_copy(&*vt.add(3));
        let set_opts: unsafe extern "system" fn(*mut c_void, u32) -> i32 = std::mem::transmute_copy(&*vt.add(9));
        let get_opts: unsafe extern "system" fn(*mut c_void, *mut u32) -> i32 = std::mem::transmute_copy(&*vt.add(10));
        let set_title: unsafe extern "system" fn(*mut c_void, *const u16) -> i32 = std::mem::transmute_copy(&*vt.add(17));
        let get_res: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32 = std::mem::transmute_copy(&*vt.add(20));

        let mut opts = 0u32;
        if get_opts(dlg, &mut opts) >= 0 {
            let _ = set_opts(dlg, opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR);
        }
        let _ = set_title(dlg, wide(title).as_ptr());

        let mut picked = None;
        if show(dlg, hwnd) >= 0 {
            let mut item: *mut c_void = null_mut();
            if get_res(dlg, &mut item) >= 0 && !item.is_null() {
                let ivt = *(item as *const *const usize);
                let rel_i: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute_copy(&*ivt.add(2));
                let get_name: unsafe extern "system" fn(*mut c_void, u32, *mut *mut u16) -> i32 = std::mem::transmute_copy(&*ivt.add(5));
                let mut pw: *mut u16 = null_mut();
                if get_name(item, SIGDN_FILESYSPATH, &mut pw) >= 0 && !pw.is_null() {
                    let mut len = 0usize;
                    while len < 1024 && *pw.add(len) != 0 {
                        len += 1;
                    }
                    picked = Some(PathBuf::from(String::from_utf16_lossy(std::slice::from_raw_parts(pw, len))));
                    CoTaskMemFree(pw.cast());
                }
                rel_i(item);
            }
        }
        release_dlg(dlg);
        picked
    }
}

fn read_clipboard_text(hwnd: HWND) -> Option<String> {
    unsafe {
        if OpenClipboard(hwnd) == 0 {
            return None;
        }
        let h = GetClipboardData(13 /* CF_UNICODETEXT */);
        let mut out = None;
        if !h.is_null() {
            let ptr = GlobalLock(h) as *const u16;
            if !ptr.is_null() {
                let mut len = 0usize;
                while len < 512 && *ptr.add(len) != 0 {
                    len += 1;
                }
                out = Some(String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len)));
                GlobalUnlock(h);
            }
        }
        CloseClipboard();
        out
    }
}

fn fill_rect(hdc: HDC, r: RECT, color: COLORREF) {
    unsafe {
        let br = CreateSolidBrush(color);
        FillRect(hdc, &r, br);
        DeleteObject(br);
    }
}

fn stroke_rect(hdc: HDC, r: RECT, color: COLORREF) {
    unsafe {
        let br = CreateSolidBrush(color);
        FrameRect(hdc, &r, br);
        DeleteObject(br);
    }
}

fn draw_text(hdc: HDC, text: &str, mut r: RECT, color: COLORREF, fmt: u32) {
    let w: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        SetTextColor(hdc, color);
        DrawTextW(hdc, w.as_ptr(), w.len() as i32, &mut r, fmt | DT_NOPREFIX | DT_END_ELLIPSIS);
    }
}

fn make_font(height: i32, bold: bool, mono: bool) -> HFONT {
    let face = wide(if mono { "Consolas" } else { "Segoe UI" });
    unsafe {
        CreateFontW(
            height, 0, 0, 0, if bold { FW_SEMIBOLD as i32 } else { FW_NORMAL as i32 },
            0, 0, 0, DEFAULT_CHARSET as u32, OUT_DEFAULT_PRECIS as u32, CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32, DEFAULT_PITCH as u32, face.as_ptr(),
        )
    }
}

fn draw_button(state: &mut AppState, hdc: HDC, r: RECT, label: &str, action: ActionId, primary: bool, font: HFONT) {
    let hovered = state.hover_action == Some(action);
    let bg = if primary {
        if hovered { 0x00FF964F } else { C_ACCENT }
    } else if hovered {
        C_HOVER
    } else {
        C_SURFACE
    };
    fill_rect(hdc, r, bg);
    stroke_rect(hdc, r, if primary { C_ACCENT } else { C_BORDER });
    unsafe { SelectObject(hdc, font) };
    draw_text(hdc, label, r, C_TEXT, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    state.hit_boxes.push(HitBox { rect: r, action });
}

fn paint(state: &mut AppState, hdc: HDC, rc: RECT) {
    state.hit_boxes.clear();
    state.row_rects.clear();
    let w = rc.right - rc.left;
    let h = rc.bottom - rc.top;
    let rail_w = state.s(186);
    let top_h = state.s(46);
    let bot_h = state.s(28);

    let f_ui = make_font(-state.s(14), false, false);
    let f_bold = make_font(-state.s(14), true, false);
    let f_title = make_font(-state.s(17), true, false);
    let f_mono = make_font(-state.s(13), false, true);
    let f_small = make_font(-state.s(12), false, false);

    unsafe { SetBkMode(hdc, TRANSPARENT as i32) };
    fill_rect(hdc, rc, C_BG);

    // Left Navigation Rail
    let rail_rc = RECT { left: 0, top: 0, right: rail_w, bottom: h - bot_h };
    fill_rect(hdc, rail_rc, C_SURFACE);
    stroke_rect(hdc, RECT { left: rail_w - 1, top: 0, right: rail_w, bottom: h - bot_h }, C_BORDER);

    unsafe { SelectObject(hdc, f_title) };
    draw_text(hdc, "YuukaaGuard", RECT { left: state.s(16), top: state.s(12), right: rail_w - 8, bottom: state.s(40) }, C_TEXT, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

    let tabs = [
        ("Scanner", Tab::Scanner, ActionId::TabScanner),
        ("Live Shield", Tab::Shield, ActionId::TabShield),
        ("Quarantine", Tab::Quarantine, ActionId::TabQuarantine),
        ("Virus DB", Tab::Database, ActionId::TabDatabase),
        ("About", Tab::About, ActionId::TabAbout),
    ];
    for (i, (name, tab, act)) in tabs.iter().enumerate() {
        let y = state.s(56 + i as i32 * 38);
        let tr = RECT { left: state.s(8), top: y, right: rail_w - state.s(8), bottom: y + state.s(32) };
        let active = state.tab == *tab;
        if active {
            fill_rect(hdc, tr, C_SEL);
            fill_rect(hdc, RECT { left: tr.left, top: tr.top + 4, right: tr.left + 3, bottom: tr.bottom - 4 }, C_ACCENT);
        } else if state.hover_action == Some(*act) {
            fill_rect(hdc, tr, C_HOVER);
        }
        unsafe { SelectObject(hdc, if active { f_bold } else { f_ui }) };
        draw_text(hdc, name, RECT { left: tr.left + state.s(14), top: tr.top, right: tr.right, bottom: tr.bottom }, if active { C_TEXT } else { C_MUTED }, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        state.hit_boxes.push(HitBox { rect: tr, action: *act });
    }

    unsafe { SelectObject(hdc, f_small) };
    draw_text(
        hdc,
        "Created by Azis Maulana\n(Yuukaa Developer)",
        RECT { left: state.s(14), top: h - bot_h - state.s(44), right: rail_w - state.s(10), bottom: h - bot_h - state.s(8) },
        C_MUTED,
        DT_LEFT | DT_WORDBREAK,
    );

    // Top Status Strip
    let top_rc = RECT { left: rail_w, top: 0, right: w, bottom: top_h };
    fill_rect(hdc, top_rc, C_SURFACE);
    stroke_rect(hdc, RECT { left: rail_w, top: top_h - 1, right: w, bottom: top_h }, C_BORDER);
    let top_txt = format!(
        "Shield: {}   |   Signatures: {}   |   Quarantine: {}",
        if state.shield.active { "ACTIVE" } else { "OFF" },
        state.db.stats.total_signatures(),
        state.quarantine.len()
    );
    unsafe { SelectObject(hdc, f_mono) };
    draw_text(hdc, &top_txt, RECT { left: rail_w + state.s(16), top: 0, right: w - state.s(16), bottom: top_h }, if state.shield.active { C_GREEN } else { C_TEXT }, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

    // Body
    let body = RECT { left: rail_w + state.s(16), top: top_h + state.s(14), right: w - state.s(16), bottom: h - bot_h - state.s(10) };
    match state.tab {
        Tab::Scanner => paint_scanner(state, hdc, body, f_ui, f_bold, f_mono, f_small),
        Tab::Shield => paint_shield(state, hdc, body, f_ui, f_bold, f_small),
        Tab::Quarantine => paint_quarantine(state, hdc, body, f_ui, f_bold, f_mono, f_small),
        Tab::Database => paint_database(state, hdc, body, f_ui, f_bold, f_mono, f_small),
        Tab::About => paint_about(state, hdc, body, f_ui, f_bold, f_title),
    }

    // Bottom Status Strip
    let bot_rc = RECT { left: 0, top: h - bot_h, right: w, bottom: h };
    fill_rect(hdc, bot_rc, C_SURFACE);
    stroke_rect(hdc, RECT { left: 0, top: h - bot_h, right: w, bottom: h - bot_h + 1 }, C_BORDER);
    unsafe { SelectObject(hdc, f_small) };
    draw_text(hdc, &state.status, RECT { left: state.s(12), top: h - bot_h, right: w - state.s(12), bottom: h }, if state.busy { C_AMBER } else { C_MUTED }, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

    unsafe {
        DeleteObject(f_ui);
        DeleteObject(f_bold);
        DeleteObject(f_title);
        DeleteObject(f_mono);
        DeleteObject(f_small);
    }
}

fn draw_scrollbar(hdc: HDC, tbl: RECT, total: usize, visible: usize, start: usize, width: i32) {
    if total <= visible || total == 0 {
        return;
    }
    let track = RECT { left: tbl.right - width - 2, top: tbl.top + 3, right: tbl.right - 2, bottom: tbl.bottom - 3 };
    fill_rect(hdc, track, C_BG);
    let track_h = (track.bottom - track.top).max(20);
    let thumb_h = ((track_h * visible as i32) / total as i32).max(18);
    let max_start = (total - visible).max(1) as i32;
    let thumb_y = track.top + ((track_h - thumb_h) * (start as i32).min(max_start)) / max_start;
    fill_rect(hdc, RECT { left: track.left, top: thumb_y, right: track.right, bottom: thumb_y + thumb_h }, C_BORDER);
}

fn paint_scanner(state: &mut AppState, hdc: HDC, b: RECT, f_ui: HFONT, f_bold: HFONT, f_mono: HFONT, f_small: HFONT) {
    let bh = state.s(28);
    let y0 = b.top;
    if state.scanning {
        draw_button(state, hdc, RECT { left: b.left, top: y0, right: b.left + state.s(120), bottom: y0 + bh }, "Stop Scan", ActionId::StopScan, true, f_bold);
    } else {
        draw_button(state, hdc, RECT { left: b.left, top: y0, right: b.left + state.s(96), bottom: y0 + bh }, "Quick Scan", ActionId::QuickScan, true, f_bold);
        draw_button(state, hdc, RECT { left: b.left + state.s(102), top: y0, right: b.left + state.s(202), bottom: y0 + bh }, "Quick Drive", ActionId::QuickDriveScan, false, f_ui);
        draw_button(state, hdc, RECT { left: b.left + state.s(208), top: y0, right: b.left + state.s(324), bottom: y0 + bh }, "Deep Full Scan", ActionId::DeepFullScan, false, f_bold);
        draw_button(state, hdc, RECT { left: b.left + state.s(330), top: y0, right: b.left + state.s(414), bottom: y0 + bh }, "Folder...", ActionId::ScanFolder, false, f_ui);
        draw_button(state, hdc, RECT { left: b.left + state.s(420), top: y0, right: b.left + state.s(492), bottom: y0 + bh }, "File...", ActionId::ScanFile, false, f_ui);
    }
    draw_button(state, hdc, RECT { left: b.right - state.s(208), top: y0, right: b.right - state.s(68), bottom: y0 + bh }, "Quarantine Item", ActionId::QuarantineSelected, false, f_bold);
    draw_button(state, hdc, RECT { left: b.right - state.s(62), top: y0, right: b.right, bottom: y0 + bh }, "Clear", ActionId::ClearHits, false, f_ui);

    // Partition / Disk Selector Strip
    let py = y0 + bh + state.s(8);
    unsafe { SelectObject(hdc, f_small) };
    draw_text(hdc, "Disk:", RECT { left: b.left, top: py, right: b.left + state.s(38), bottom: py + state.s(24) }, C_MUTED, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
    let mut dx = b.left + state.s(40);
    let drives = state.drives.clone();
    for ch in &drives {
        if dx + state.s(42) > b.right - state.s(54) {
            break;
        }
        draw_button(state, hdc, RECT { left: dx, top: py, right: dx + state.s(38), bottom: py + state.s(24) }, &format!("{ch}:"), ActionId::SelectScanDrive(Some(*ch)), state.selected_drive == Some(*ch), f_bold);
        dx += state.s(43);
    }
    draw_button(state, hdc, RECT { left: dx, top: py, right: dx + state.s(44), bottom: py + state.s(24) }, "ALL", ActionId::SelectScanDrive(None), state.selected_drive.is_none(), f_bold);

    let mut tbl_top = py + state.s(32);
    if state.scanning {
        let bar = RECT { left: b.left, top: tbl_top, right: b.right, bottom: tbl_top + state.s(24) };
        fill_rect(hdc, bar, C_SURFACE);
        stroke_rect(hdc, bar, C_BORDER);
        let spin = ["|", "/", "-", "\\"][state.anim_tick % 4];
        let bw = (bar.right - bar.left - 2).max(40);
        let sweep_w = (bw / 4).max(24);
        let sweep_x = bar.left + 1 + ((state.anim_tick as i32 * 18) % (bw - sweep_w + 1).max(1));
        fill_rect(hdc, RECT { left: sweep_x, top: bar.bottom - state.s(3), right: sweep_x + sweep_w, bottom: bar.bottom - 1 }, C_ACCENT);
        unsafe { SelectObject(hdc, f_small) };
        let prog_lbl = format!("[{spin}] Checked {} files — {}", state.scanned_count, state.scan_current_path);
        draw_text(hdc, &prog_lbl, RECT { left: bar.left + state.s(8), top: bar.top, right: bar.right - state.s(8), bottom: bar.bottom - state.s(3) }, C_AMBER, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        tbl_top += state.s(30);
    }

    let tbl = RECT { left: b.left, top: tbl_top, right: b.right, bottom: b.bottom };
    fill_rect(hdc, tbl, C_SURFACE);
    stroke_rect(hdc, tbl, C_BORDER);

    if state.hits.is_empty() {
        let msg = if state.scanning {
            format!("Scanning in progress ({} files checked) — 0 threats flagged so far.", state.scanned_count)
        } else {
            "Pick Quick Scan, or choose a disk (C:, G:, ALL) + Quick Drive / Deep Full Scan.".into()
        };
        unsafe { SelectObject(hdc, f_ui) };
        draw_text(hdc, &msg, tbl, C_MUTED, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        return;
    }

    let row_h = state.s(40);
    let max_rows = ((tbl.bottom - tbl.top - 8) / row_h).max(1) as usize;
    let total = state.hits.len();
    let start = (state.scroll_y.max(0) as usize).min(total.saturating_sub(1));
    for (vis_idx, hit) in state.hits.iter().skip(start).take(max_rows).enumerate() {
        let i = start + vis_idx;
        let ry = tbl.top + 4 + vis_idx as i32 * row_h;
        let rr = RECT { left: tbl.left + 1, top: ry, right: tbl.right - state.s(10), bottom: ry + row_h };
        if state.selected_hit_idx == Some(i) {
            fill_rect(hdc, rr, C_SEL);
        } else if vis_idx % 2 == 1 {
            fill_rect(hdc, rr, C_ROW_ALT);
        }
        let lvl_col = match hit.level {
            scanner::ThreatLevel::Critical => C_RED,
            scanner::ThreatLevel::High => C_AMBER,
            scanner::ThreatLevel::Medium => C_ACCENT,
        };
        let pid_tag = hit.pid.map_or_else(String::new, |p| format!(" (PID {p})"));
        unsafe { SelectObject(hdc, f_bold) };
        draw_text(hdc, &format!("[{}] {}{pid_tag}", hit.level.label(), hit.threat_name), RECT { left: rr.left + state.s(10), top: ry + 2, right: rr.right - state.s(110), bottom: ry + state.s(20) }, lvl_col, DT_LEFT | DT_SINGLELINE);
        unsafe { SelectObject(hdc, f_mono) };
        draw_text(hdc, hit.sig.label(), RECT { left: rr.right - state.s(105), top: ry + 2, right: rr.right - state.s(10), bottom: ry + state.s(20) }, C_MUTED, DT_RIGHT | DT_SINGLELINE);
        unsafe { SelectObject(hdc, f_small) };
        let sub = format!("{} — {}", hit.path.display(), hit.reason);
        draw_text(hdc, &sub, RECT { left: rr.left + state.s(10), top: ry + state.s(20), right: rr.right - state.s(10), bottom: ry + row_h }, C_MUTED, DT_LEFT | DT_SINGLELINE);
        state.row_rects.push((rr, i));
    }
    draw_scrollbar(hdc, tbl, total, max_rows, start, state.s(6));
}

fn paint_shield(state: &mut AppState, hdc: HDC, b: RECT, f_ui: HFONT, f_bold: HFONT, f_small: HFONT) {
    let card = RECT { left: b.left, top: b.top, right: b.right, bottom: b.top + state.s(108) };
    fill_rect(hdc, card, C_SURFACE);
    stroke_rect(hdc, card, C_BORDER);

    let auto_pause = state.shield.shared.lock().map_or(true, |g| g.auto_pause_game);
    unsafe { SelectObject(hdc, f_bold) };
    let hdr = if state.shield.active {
        let last_f = if state.last_shield_file.is_empty() { String::new() } else { format!(" | Last: {}", state.last_shield_file) };
        format!("LIVE SHIELD: ACTIVE (Watches Downloads, Temp, Desktop, Startup • {} scanned{last_f})", state.shield_checked_count)
    } else {
        "LIVE SHIELD: STANDBY (Click Enable Live Shield to monitor high-risk folders)".into()
    };
    draw_text(hdc, &hdr, RECT { left: card.left + state.s(14), top: card.top + state.s(12), right: card.right - state.s(14), bottom: card.top + state.s(34) }, if state.shield.active { C_GREEN } else { C_TEXT }, DT_LEFT | DT_SINGLELINE);

    unsafe { SelectObject(hdc, f_small) };
    draw_text(hdc, "User-mode shield complements Windows Defender without kernel driver conflicts or game anti-cheat issues.", RECT { left: card.left + state.s(14), top: card.top + state.s(36), right: card.right - state.s(14), bottom: card.top + state.s(54) }, C_MUTED, DT_LEFT | DT_SINGLELINE);

    let bh = state.s(28);
    let by = card.top + state.s(64);
    draw_button(state, hdc, RECT { left: card.left + state.s(14), top: by, right: card.left + state.s(176), bottom: by + bh }, if state.shield.active { "Disable Live Shield" } else { "Enable Live Shield" }, ActionId::ToggleShield, true, f_bold);
    draw_button(state, hdc, RECT { left: card.left + state.s(184), top: by, right: card.left + state.s(356), bottom: by + bh }, if auto_pause { "Game Auto-Pause: ON" } else { "Game Auto-Pause: OFF" }, ActionId::ToggleAutoPause, auto_pause, f_small);
    draw_button(state, hdc, RECT { left: card.left + state.s(364), top: by, right: card.right - state.s(14), bottom: by + bh }, "Audit Startup & Running Procs", ActionId::AuditSystem, false, f_bold);

    let ey = card.bottom + state.s(14);
    draw_button(state, hdc, RECT { left: b.left, top: ey, right: b.left + state.s(140), bottom: ey + bh }, "Exclude Folder...", ActionId::AddExclusionFolder, false, f_ui);
    draw_button(state, hdc, RECT { left: b.left + state.s(148), top: ey, right: b.left + state.s(298), bottom: ey + bh }, "Add Game Folders", ActionId::AddGameExclusions, false, f_bold);
    draw_button(state, hdc, RECT { left: b.right - state.s(132), top: ey, right: b.right, bottom: ey + bh }, "Remove Selected", ActionId::RemoveExclusion, false, f_ui);

    let tbl = RECT { left: b.left, top: ey + bh + state.s(10), right: b.right, bottom: b.bottom };
    fill_rect(hdc, tbl, C_SURFACE);
    stroke_rect(hdc, tbl, C_BORDER);
    if state.exclusions.is_empty() {
        unsafe { SelectObject(hdc, f_ui) };
        draw_text(hdc, "No excluded folders. Click 'Add Game Folders' to whitelist Steam/Epic/Riot folders.", tbl, C_MUTED, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        return;
    }
    let row_h = state.s(26);
    let max_rows = ((tbl.bottom - tbl.top - 8) / row_h).max(1) as usize;
    for (i, p) in state.exclusions.iter().take(max_rows).enumerate() {
        let ry = tbl.top + 4 + i as i32 * row_h;
        let rr = RECT { left: tbl.left + 1, top: ry, right: tbl.right - 1, bottom: ry + row_h };
        if state.selected_excl_idx == Some(i) {
            fill_rect(hdc, rr, C_SEL);
        } else if i % 2 == 1 {
            fill_rect(hdc, rr, C_ROW_ALT);
        }
        unsafe { SelectObject(hdc, f_ui) };
        draw_text(hdc, &format!("Excluded: {}", p.display()), RECT { left: rr.left + state.s(12), top: ry, right: rr.right - state.s(12), bottom: ry + row_h }, C_TEXT, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        state.row_rects.push((rr, i));
    }
}

fn paint_quarantine(state: &mut AppState, hdc: HDC, b: RECT, f_ui: HFONT, f_bold: HFONT, f_mono: HFONT, f_small: HFONT) {
    let bh = state.s(30);
    draw_button(state, hdc, RECT { left: b.left, top: b.top, right: b.left + state.s(176), bottom: b.top + bh }, "Restore & Whitelist", ActionId::RestoreQuarantine, true, f_bold);
    draw_button(state, hdc, RECT { left: b.left + state.s(184), top: b.top, right: b.left + state.s(334), bottom: b.top + bh }, "Delete Permanently", ActionId::DeleteQuarantine, false, f_ui);
    draw_button(state, hdc, RECT { left: b.right - state.s(90), top: b.top, right: b.right, bottom: b.top + bh }, "Refresh", ActionId::RefreshQuarantine, false, f_ui);

    let tbl = RECT { left: b.left, top: b.top + bh + state.s(12), right: b.right, bottom: b.bottom };
    fill_rect(hdc, tbl, C_SURFACE);
    stroke_rect(hdc, tbl, C_BORDER);

    if state.quarantine.is_empty() {
        unsafe { SelectObject(hdc, f_ui) };
        draw_text(hdc, "Quarantine vault is empty.", tbl, C_MUTED, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        return;
    }

    let row_h = state.s(38);
    let max_rows = ((tbl.bottom - tbl.top - 8) / row_h).max(1) as usize;
    for (i, q) in state.quarantine.iter().take(max_rows).enumerate() {
        let ry = tbl.top + 4 + i as i32 * row_h;
        let rr = RECT { left: tbl.left + 1, top: ry, right: tbl.right - 1, bottom: ry + row_h };
        if state.selected_q_idx == Some(i) {
            fill_rect(hdc, rr, C_SEL);
        } else if i % 2 == 1 {
            fill_rect(hdc, rr, C_ROW_ALT);
        }
        unsafe { SelectObject(hdc, f_bold) };
        draw_text(hdc, &q.threat_name, RECT { left: rr.left + state.s(10), top: ry + 2, right: rr.right - state.s(110), bottom: ry + state.s(18) }, C_AMBER, DT_LEFT | DT_SINGLELINE);
        unsafe { SelectObject(hdc, f_mono) };
        draw_text(hdc, &format_bytes(q.size_bytes), RECT { left: rr.right - state.s(100), top: ry + 2, right: rr.right - state.s(10), bottom: ry + state.s(18) }, C_MUTED, DT_RIGHT | DT_SINGLELINE);
        unsafe { SelectObject(hdc, f_small) };
        let short_sha = &q.sha256_hex[..q.sha256_hex.len().min(12)];
        draw_text(hdc, &format!("Original: {}  •  {}  •  {short_sha}", q.original_path.display(), q.reason), RECT { left: rr.left + state.s(10), top: ry + state.s(19), right: rr.right - state.s(10), bottom: ry + row_h }, C_MUTED, DT_LEFT | DT_SINGLELINE);
        state.row_rects.push((rr, i));
    }
}

fn paint_database(state: &mut AppState, hdc: HDC, b: RECT, f_ui: HFONT, f_bold: HFONT, f_mono: HFONT, f_small: HFONT) {
    let card = RECT { left: b.left, top: b.top, right: b.right, bottom: b.top + state.s(265) };
    fill_rect(hdc, card, C_SURFACE);
    stroke_rect(hdc, card, C_BORDER);

    let st = &state.db.stats;
    unsafe { SelectObject(hdc, f_bold) };
    draw_text(hdc, "Local Virus Signature Index (yuukaadb.bin + Bloom Filter)", RECT { left: card.left + state.s(18), top: card.top + state.s(16), right: card.right - state.s(18), bottom: card.top + state.s(38) }, C_TEXT, DT_LEFT | DT_SINGLELINE);

    unsafe { SelectObject(hdc, f_mono) };
    let key_txt = if state.has_auth_key { "Configured" } else { "Not set (optional)" };
    let ts_txt = if st.updated_unix > 0 { format!("epoch {}", st.updated_unix) } else { "Built-in".into() };
    let stats_txt = format!(
        "Total Signatures   : {} (incl. built-in EICAR + Heuristic Engine)\nSHA-256 Hashes     : {}   |   MD5 (.hdb): {}   |   PE Sec (.mdb): {}\nBloom Filter RAM   : {}   |   Disk DB Size: {}\nMalwareBazaar Key  : {}   |   Updated: {}\nLast Source        : {}",
        st.total_signatures(),
        st.sha256_count,
        st.md5_count,
        st.pe_sec_count,
        format_bytes(st.bloom_bytes as u64),
        format_bytes(st.db_file_bytes),
        key_txt,
        ts_txt,
        st.source_note
    );
    draw_text(hdc, &stats_txt, RECT { left: card.left + state.s(18), top: card.top + state.s(46), right: card.right - state.s(18), bottom: card.top + state.s(176) }, C_MUTED, DT_LEFT | DT_WORDBREAK);

    let bh = state.s(30);
    let by1 = card.top + state.s(182);
    draw_button(state, hdc, RECT { left: card.left + state.s(18), top: by1, right: card.left + state.s(236), bottom: by1 + bh }, "Sync Public Feeds (Free)", ActionId::SyncPublicFeeds, true, f_bold);
    draw_button(state, hdc, RECT { left: card.left + state.s(244), top: by1, right: card.left + state.s(486), bottom: by1 + bh }, "Import (.cvd/.hsb/.txt/.json)", ActionId::ImportLocalDb, false, f_ui);
    draw_button(state, hdc, RECT { left: card.left + state.s(494), top: by1, right: card.right - state.s(18), bottom: by1 + bh }, "Sync ClamAV (freshclam)", ActionId::SyncClamAvOfficial, false, f_ui);

    let by2 = card.top + state.s(222);
    draw_button(state, hdc, RECT { left: card.left + state.s(18), top: by2, right: card.left + state.s(236), bottom: by2 + state.s(28) }, "Sync MalwareBazaar (Key)", ActionId::SyncMalwareBazaar, false, f_small);
    draw_button(state, hdc, RECT { left: card.left + state.s(244), top: by2, right: card.left + state.s(462), bottom: by2 + state.s(28) }, "Save Auth-Key (Clipboard)", ActionId::SaveAuthKeyClipboard, false, f_small);
}

fn paint_about(state: &mut AppState, hdc: HDC, b: RECT, f_ui: HFONT, f_bold: HFONT, f_title: HFONT) {
    let card = RECT { left: b.left, top: b.top, right: b.right, bottom: b.top + state.s(300) };
    fill_rect(hdc, card, C_SURFACE);
    stroke_rect(hdc, card, C_BORDER);

    unsafe { SelectObject(hdc, f_title) };
    draw_text(hdc, "YuukaaGuard v0.1.1 (x64 Native Win32 Rust Security)", RECT { left: card.left + state.s(18), top: card.top + state.s(18), right: card.right - state.s(18), bottom: card.top + state.s(44) }, C_TEXT, DT_LEFT | DT_SINGLELINE);

    unsafe { SelectObject(hdc, f_bold) };
    draw_text(hdc, "Created by Azis Maulana (Yuukaa Developer)", RECT { left: card.left + state.s(18), top: card.top + state.s(48), right: card.right - state.s(18), bottom: card.top + state.s(70) }, C_ACCENT, DT_LEFT | DT_SINGLELINE);

    unsafe { SelectObject(hdc, f_ui) };
    draw_text(
        hdc,
        "Lightweight Pure-Rust security companion designed to pair cleanly with Windows Defender:\n\n- Virus DB Index: Parses ClamAV (.cvd/.hdb/.hsb/.mdb) & MalwareBazaar SHA-256 feeds into a compact binary index + <= 8 MB Bloom filter.\n- Heuristic PE & Script Engine: Windows CNG MD5/SHA-256, Shannon entropy (packing), RWX sections, offline WinVerifyTrust signatures, and PowerShell/LNK/MSHTA dropper rules.\n- Real-Time Folder Shield & Audit: ReadDirectoryChangesW monitor for Downloads/Temp/Desktop/Startup with automatic Game Fullscreen pause, Startup/Process spoof checks, and reversible XOR Quarantine.",
        RECT { left: card.left + state.s(18), top: card.top + state.s(78), right: card.right - state.s(18), bottom: card.top + state.s(280) },
        C_MUTED,
        DT_LEFT | DT_WORDBREAK,
    );
}

fn is_installed_mode() -> bool {
    std::env::current_exe()
        .ok()
        .is_some_and(|p| p.to_string_lossy().to_ascii_lowercase().contains("program files"))
}

fn add_tray_icon(hwnd: HWND) {
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = 1;
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY;
    nid.hIcon = unsafe { LoadIconW(GetModuleHandleW(null()), 1 as _) };
    for (i, c) in "YuukaaGuard — Azis Maulana".encode_utf16().take(127).enumerate() {
        nid.szTip[i] = c;
    }
    unsafe { Shell_NotifyIconW(NIM_ADD, &nid) };
}

fn remove_tray_icon(hwnd: HWND) {
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = 1;
    unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) };
}

fn show_tray_menu(state: &AppState, hwnd: HWND) {
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        AppendMenuW(menu, MF_STRING, IDM_OPEN, wide("Open YuukaaGuard").as_ptr());
        AppendMenuW(menu, MF_STRING, IDM_QUICK_SCAN, wide("Run Quick Scan").as_ptr());
        let sh_lbl = if state.shield.active { "Disable Live Shield" } else { "Enable Live Shield" };
        AppendMenuW(menu, MF_STRING, IDM_SHIELD, wide(sh_lbl).as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, IDM_EXIT, wide("Exit YuukaaGuard").as_ptr());

        let mut pt = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd);
        TrackPopupMenu(menu, TPM_RIGHTALIGN | TPM_BOTTOMALIGN, pt.x, pt.y, 0, hwnd, null());
        DestroyMenu(menu);
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut AppState;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    }
    let state = unsafe { &mut *ptr };
    match msg {
        WM_ERASEBKGND => 1,
        WM_TIMER if wp == TIMER_ANIM => {
            if state.scanning && unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 } {
                state.anim_tick = state.anim_tick.wrapping_add(1);
                unsafe { InvalidateRect(hwnd, null(), 0) };
            }
            0
        }
        WM_WORKER_DONE => {
            state.poll_worker();
            unsafe { InvalidateRect(hwnd, null(), 0) };
            0
        }
        WM_SHIELD_EVENT => {
            state.poll_shield();
            unsafe { InvalidateRect(hwnd, null(), 0) };
            0
        }
        WM_MOUSEMOVE => {
            let x = (lp & 0xFFFF) as i16 as i32;
            let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
            let hit = state.hit_boxes.iter().find(|h| x >= h.rect.left && x < h.rect.right && y >= h.rect.top && y < h.rect.bottom).map(|h| h.action);
            if hit != state.hover_action {
                state.hover_action = hit;
                unsafe { InvalidateRect(hwnd, null(), 0) };
            }
            let mut tme = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            unsafe { TrackMouseEvent(&mut tme) };
            0
        }
        WM_MOUSELEAVE => {
            if state.hover_action.is_some() {
                state.hover_action = None;
                unsafe { InvalidateRect(hwnd, null(), 0) };
            }
            0
        }
        WM_LBUTTONDOWN => {
            let x = (lp & 0xFFFF) as i16 as i32;
            let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
            if let Some(act) = state.hit_boxes.iter().find(|h| x >= h.rect.left && x < h.rect.right && y >= h.rect.top && y < h.rect.bottom).map(|h| h.action) {
                state.trigger(act);
                return 0;
            }
            if let Some(&(_, idx)) = state.row_rects.iter().find(|(r, _)| x >= r.left && x < r.right && y >= r.top && y < r.bottom) {
                match state.tab {
                    Tab::Scanner => state.selected_hit_idx = Some(idx),
                    Tab::Shield => state.selected_excl_idx = Some(idx),
                    Tab::Quarantine => state.selected_q_idx = Some(idx),
                    _ => {}
                }
                unsafe { InvalidateRect(hwnd, null(), 0) };
            }
            0
        }
        WM_DPICHANGED => {
            state.dpi = (wp & 0xFFFF) as u32;
            unsafe { InvalidateRect(hwnd, null(), 0) };
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp >> 16) & 0xFFFF) as i16;
            if delta < 0 {
                state.scroll_y += 3;
            } else if delta > 0 {
                state.scroll_y = (state.scroll_y - 3).max(0);
            }
            unsafe { InvalidateRect(hwnd, null(), 0) };
            0
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            let mut rc: RECT = unsafe { std::mem::zeroed() };
            unsafe { GetClientRect(hwnd, &mut rc) };
            let w = (rc.right - rc.left).max(1);
            let h = (rc.bottom - rc.top).max(1);
            let mem_dc = unsafe { CreateCompatibleDC(hdc) };
            let bmp = unsafe { CreateCompatibleBitmap(hdc, w, h) };
            let old = unsafe { SelectObject(mem_dc, bmp) };
            paint(state, mem_dc, rc);
            unsafe {
                BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
                SelectObject(mem_dc, old);
                DeleteObject(bmp);
                DeleteDC(mem_dc);
                EndPaint(hwnd, &ps);
            }
            0
        }
        WM_CLOSE => {
            unsafe { KillTimer(hwnd, TIMER_ANIM) };
            if is_installed_mode() {
                unsafe { ShowWindow(hwnd, SW_HIDE) };
                0
            } else {
                unsafe { DestroyWindow(hwnd) };
                0
            }
        }
        WM_TRAY => {
            let ev = (lp & 0xFFFF) as u32;
            if ev == WM_LBUTTONUP || ev == WM_LBUTTONDBLCLK {
                unsafe {
                    ShowWindow(hwnd, SW_RESTORE);
                    SetForegroundWindow(hwnd);
                    if state.scanning {
                        SetTimer(hwnd, TIMER_ANIM, 150, None);
                    }
                    InvalidateRect(hwnd, null(), 0);
                }
            } else if ev == WM_RBUTTONUP {
                show_tray_menu(state, hwnd);
            }
            0
        }
        WM_COMMAND => {
            match wp & 0xFFFF {
                IDM_OPEN => unsafe {
                    ShowWindow(hwnd, SW_RESTORE);
                    SetForegroundWindow(hwnd);
                    if state.scanning {
                        SetTimer(hwnd, TIMER_ANIM, 150, None);
                    }
                    InvalidateRect(hwnd, null(), 0);
                },
                IDM_QUICK_SCAN => {
                    state.tab = Tab::Scanner;
                    state.trigger(ActionId::QuickScan);
                }
                IDM_SHIELD => state.trigger(ActionId::ToggleShield),
                IDM_EXIT => unsafe {
                    DestroyWindow(hwnd);
                },
                _ => {}
            }
            0
        }
        WM_DESTROY => {
            state.shield.stop();
            remove_tray_icon(hwnd);
            unsafe {
                KillTimer(hwnd, TIMER_ANIM);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
                PostQuitMessage(0);
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// Parses CLI startup flags for headless DB sync, silent tray start, and auto Live Shield activation.
fn parse_startup_flags<I, S>(args: I) -> (bool, bool, bool)
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut sync_public = false;
    let mut start_tray = false;
    let mut start_shield = false;
    for raw in args {
        match raw.as_ref().trim().to_ascii_lowercase().as_str() {
            "--sync-public" => sync_public = true,
            "--tray" | "-tray" | "--background" | "--minimized" => start_tray = true,
            "--shield" | "-shield" => start_shield = true,
            _ => {}
        }
    }
    (sync_public, start_tray, start_shield)
}

fn main() {
    let (sync_public, start_tray, start_shield) = parse_startup_flags(std::env::args().skip(1));
    if sync_public {
        let code = match db::sync_public_feeds(&db::default_db_path(), true) {
            Ok(_) => 0,
            Err(_) => 1,
        };
        std::process::exit(code);
    }
    unsafe {
        let _ = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let hinst: HINSTANCE = unsafe { GetModuleHandleW(null()) };
    let cls = wide("YuukaaGuardWnd");
    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinst,
        hCursor: unsafe { LoadCursorW(null_mut(), IDC_ARROW) },
        lpszClassName: cls.as_ptr(),
        ..unsafe { std::mem::zeroed() }
    };
    unsafe { RegisterClassW(&wc) };

    let title = wide("YuukaaGuard — Created by Azis Maulana (Yuukaa Developer)");
    let style = if start_tray { WS_OVERLAPPEDWINDOW } else { WS_OVERLAPPEDWINDOW | WS_VISIBLE };
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            cls.as_ptr(),
            title.as_ptr(),
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            940,
            600,
            null_mut(),
            null_mut(),
            hinst,
            null(),
        )
    };
    if hwnd.is_null() {
        unsafe { CoUninitialize() };
        return;
    }

    let dark: i32 = 1;
    unsafe { DwmSetWindowAttribute(hwnd, 20, (&dark as *const i32).cast(), 4) };

    let mut state = Box::new(AppState::new(hwnd));
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi > 0 {
        state.dpi = dpi;
    }
    if start_shield {
        let tx = state.shield_tx.clone();
        state.shield.start(hwnd, WM_SHIELD_EVENT, tx);
        state.status = "Live Folder Shield ON — watching Downloads, Temp, Desktop & Startup.".into();
    }
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);
        add_tray_icon(hwnd);
    }

    let mut msg: MSG = unsafe { std::mem::zeroed() };
    while unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    unsafe { CoUninitialize() };
}

#[cfg(test)]
mod tests {
    use super::parse_startup_flags;

    #[test]
    fn startup_flags_parse_tray_and_shield() {
        assert_eq!(parse_startup_flags(["--tray", "--shield"]), (false, true, true));
        assert_eq!(parse_startup_flags(["--sync-public"]), (true, false, false));
        assert_eq!(parse_startup_flags(["--background"]), (false, true, false));
    }
}
