#![cfg_attr(not(test), windows_subsystem = "windows")]
//! YuukaaCleaner — Native Win32 Cleaner, Analyzer, App Sleeper & Game Booster.
//! Created by Azis Maulana (Yuukaa Developer).

mod booster;
mod cleaner;
mod hud;
mod optimizer;
mod sleeper;
mod vram;

use std::{
    collections::HashMap,
    ptr::{null, null_mut},
    sync::mpsc::{self, Receiver, Sender},
    thread,
};
use windows_sys::Win32::{
    Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::{
        Dwm::DwmSetWindowAttribute,
        Gdi::*,
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext},
        Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent},
        Shell::{NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW},
        WindowsAndMessaging::*,
    },
};

use booster::{BoostSession, RamStatus};
use cleaner::{CleanCategory, CleanReport, SmartJunkItem, SmartProgress, format_bytes};
use hud::HudController;
use optimizer::DriveOptEntry;
use sleeper::{ProcessEntry, SleepState};
use vram::{VramAdapterInfo, VramFocusSession, VramSnapshot};

const WM_WORKER_DONE: u32 = WM_APP + 1;
const WM_TRAY: u32 = WM_APP + 2;
const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_RAM: usize = 1;
const TIMER_ANIM: usize = 2;
const TIMER_BOOST: usize = 3;

const IDM_OPEN: usize = 2001;
const IDM_TRIM: usize = 2002;
const IDM_BOOST: usize = 2003;
const IDM_WAKE: usize = 2004;
const IDM_HUD: usize = 2006;
const IDM_VRAM: usize = 2007;
const IDM_EXIT: usize = 2005;

// Utilitarian dark slate palette (BGR for Win32 COLORREF: 0x00BBGGRR).
const C_BG: COLORREF = 0x00181311;      // #111318
const C_SURFACE: COLORREF = 0x00221B18; // #181B22
const C_ROW_ALT: COLORREF = 0x001D1714; // #14171D
const C_HOVER: COLORREF = 0x002B231E;   // #1E232B
const C_SEL: COLORREF = 0x003D2B1F;     // #1F2B3D
const C_BORDER: COLORREF = 0x003A2F2A;  // #2A2F3A
const C_TEXT: COLORREF = 0x00EFE9E6;    // #E6E9EF
const C_MUTED: COLORREF = 0x00A7938B;   // #8B93A7
const C_ACCENT: COLORREF = 0x00F6823B;  // #3B82F6
const C_GREEN: COLORREF = 0x005EC522;   // #22C55E
const C_AMBER: COLORREF = 0x000B9EF5;   // #F59E0B
const C_RED: COLORREF = 0x004444EF;     // #EF4444

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Cleaner,
    Optimize,
    Sleeper,
    Booster,
    VramFocus,
    About,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CleanerView {
    Categories,
    FolderScan,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ActionId {
    TabCleaner,
    TabOptimize,
    TabSleeper,
    TabBooster,
    TabVramFocus,
    TabAbout,
    AnalyzeCats,
    CleanCats,
    ViewCategories,
    ViewFolderScan,
    SelectScanDrive(char),
    ScanSelectedDrive,
    CleanSmartFound,
    RefreshDrives,
    OptimizeDrive,
    DeepSysOpt,
    RefreshProcs,
    EcoSelected,
    SleepSelected,
    WakeSelected,
    WakeAll,
    ToggleBoost,
    ToggleHud,
    TrimRam,
    RefreshVram,
    ToggleVramFocus,
    ReclaimVramNow,
    ToggleVramAutoSwitch,
    ToggleVramAutoMin,
    ToggleVramPauseWall,
    RestoreDefaults,
}

#[derive(Clone)]
struct HitBox {
    rect: RECT,
    action: ActionId,
}

enum WorkerMsg {
    Analyzed(Vec<CleanCategory>),
    Cleaned(Vec<CleanCategory>, CleanReport),
    SmartProgressMsg(SmartProgress),
    SmartDone(SmartProgress),
    SmartCleaned(Vec<SmartJunkItem>, CleanReport),
    Trimmed(usize, u64),
    DriveOptimized(usize, String),
    DeepSysOptimized(String),
    BoostEnabled(BoostSession, HashMap<u32, SleepState>),
    BoostDisabled(BoostSession, HashMap<u32, SleepState>),
    VramSampled(VramSnapshot),
    VramFocusEnabled(VramFocusSession, HashMap<u32, SleepState>, VramSnapshot),
    VramFocusDisabled(VramFocusSession, HashMap<u32, SleepState>, VramSnapshot),
    VramReclaimed(usize, usize, u64, VramSnapshot),
}

struct AppState {
    hwnd: HWND,
    dpi: u32,
    tab: Tab,
    cleaner_view: CleanerView,
    categories: Vec<CleanCategory>,
    scan_drive: char,
    smart_items: Vec<SmartJunkItem>,
    smart_progress: Option<SmartProgress>,
    anim_tick: usize,
    drives: Vec<DriveOptEntry>,
    selected_drive_idx: Option<usize>,
    procs: Vec<ProcessEntry>,
    tracked_sleep: HashMap<u32, SleepState>,
    selected_proc_idx: Option<usize>,
    selected_game_pid: Option<u32>,
    boost: BoostSession,
    hud: HudController,
    vram_adapter: VramAdapterInfo,
    vram_snap: VramSnapshot,
    vram_focus: VramFocusSession,
    vram_cached_by_pid: HashMap<u32, u64>,
    vram_sampling: bool,
    ram: RamStatus,
    scroll_y: i32,
    busy: bool,
    status: String,
    hits: Vec<HitBox>,
    row_rects: Vec<(RECT, usize)>,
    hover_action: Option<ActionId>,
    tx: Sender<WorkerMsg>,
    rx: Receiver<WorkerMsg>,
}

impl AppState {
    fn new(hwnd: HWND) -> Self {
        let (tx, rx) = mpsc::channel();
        let tracked = HashMap::new();
        let procs = sleeper::list_processes(&tracked);
        let drives = optimizer::list_drives();
        let scan_drive = drives.first().map(|d| d.letter).unwrap_or('C');
        let elevated = vram::is_elevated();
        if elevated {
            vram::enable_admin_privileges();
        }
        let vram_adapter = vram::detect_primary_gpu();
        let vram_snap = VramSnapshot {
            adapter: vram_adapter.clone(),
            elevated,
            ..Default::default()
        };
        Self {
            hwnd,
            dpi: 96,
            tab: Tab::Cleaner,
            cleaner_view: CleanerView::Categories,
            categories: cleaner::default_categories(),
            scan_drive,
            smart_items: vec![],
            smart_progress: None,
            anim_tick: 0,
            drives,
            selected_drive_idx: Some(0),
            procs,
            tracked_sleep: tracked,
            selected_proc_idx: None,
            selected_game_pid: None,
            boost: BoostSession::default(),
            hud: HudController::default(),
            vram_adapter,
            vram_snap,
            vram_focus: VramFocusSession::default(),
            vram_cached_by_pid: HashMap::new(),
            vram_sampling: false,
            ram: booster::ram_status(),
            scroll_y: 0,
            busy: false,
            status: "Ready — Click Analyze to scan safe junk categories (no files deleted yet).".into(),
            hits: vec![],
            row_rects: vec![],
            hover_action: None,
            tx,
            rx,
        }
    }

    fn s(&self, px: i32) -> i32 {
        (px * self.dpi as i32) / 96
    }

    fn trigger(&mut self, action: ActionId) {
        match action {
            ActionId::TabCleaner => {
                self.tab = Tab::Cleaner;
                self.scroll_y = 0;
            }
            ActionId::TabOptimize => {
                self.tab = Tab::Optimize;
                self.scroll_y = 0;
                self.drives = optimizer::list_drives();
            }
            ActionId::TabSleeper => {
                self.tab = Tab::Sleeper;
                self.scroll_y = 0;
                self.procs = sleeper::list_processes(&self.tracked_sleep);
            }
            ActionId::TabBooster => {
                self.tab = Tab::Booster;
                self.scroll_y = 0;
                self.procs = sleeper::list_processes(&self.tracked_sleep);
                self.ram = booster::ram_status();
            }
            ActionId::TabVramFocus => {
                self.tab = Tab::VramFocus;
                self.scroll_y = 0;
                self.refresh_vram_async();
            }
            ActionId::TabAbout => {
                self.tab = Tab::About;
                self.scroll_y = 0;
            }
            ActionId::ViewCategories => {
                self.cleaner_view = CleanerView::Categories;
                self.scroll_y = 0;
            }
            ActionId::ViewFolderScan => {
                self.cleaner_view = CleanerView::FolderScan;
                self.scroll_y = 0;
            }
            ActionId::AnalyzeCats if !self.busy => {
                self.busy = true;
                self.status = "Analyzing temporary files and caches...".into();
                let mut cats = self.categories.clone();
                let tx = self.tx.clone();
                let hwnd = self.hwnd as isize;
                thread::spawn(move || {
                    cleaner::analyze_categories(&mut cats);
                    let _ = tx.send(WorkerMsg::Analyzed(cats));
                    unsafe { PostMessageW(hwnd as HWND, WM_WORKER_DONE, 0, 0) };
                });
            }
            ActionId::CleanCats if !self.busy => {
                self.busy = true;
                self.status = "Cleaning selected categories...".into();
                let mut cats = self.categories.clone();
                let tx = self.tx.clone();
                let hwnd = self.hwnd as isize;
                thread::spawn(move || {
                    let report = cleaner::clean_selected(&mut cats);
                    let _ = tx.send(WorkerMsg::Cleaned(cats, report));
                    unsafe { PostMessageW(hwnd as HWND, WM_WORKER_DONE, 0, 0) };
                });
            }
            ActionId::SelectScanDrive(ch) if !self.busy => {
                self.scan_drive = ch;
                self.status = format!("Selected partition {ch}: — click Scan Drive to find safe junk.");
            }
            ActionId::ScanSelectedDrive if !self.busy => {
                self.start_smart_scan(self.scan_drive);
            }
            ActionId::CleanSmartFound if !self.busy && !self.smart_items.is_empty() => {
                self.busy = true;
                self.status = "Cleaning selected items...".into();
                let mut items = self.smart_items.clone();
                let tx = self.tx.clone();
                let hwnd = self.hwnd as isize;
                thread::spawn(move || {
                    let report = cleaner::clean_smart_items(&mut items);
                    let _ = tx.send(WorkerMsg::SmartCleaned(items, report));
                    unsafe { PostMessageW(hwnd as HWND, WM_WORKER_DONE, 0, 0) };
                });
            }
            ActionId::RefreshDrives => {
                self.drives = optimizer::list_drives();
                self.status = format!("Detected {} fixed drives.", self.drives.len());
            }
            ActionId::OptimizeDrive if !self.busy => {
                if let Some(idx) = self.selected_drive_idx
                    && let Some(d) = self.drives.get(idx).cloned()
                {
                    self.busy = true;
                    self.status = format!("Optimizing {}: ({})...", d.letter, d.kind.label());
                    let tx = self.tx.clone();
                    let hwnd = self.hwnd as isize;
                    thread::spawn(move || {
                        let msg = optimizer::optimize_drive(d.letter, d.kind);
                        let _ = tx.send(WorkerMsg::DriveOptimized(idx, msg));
                        unsafe { PostMessageW(hwnd as HWND, WM_WORKER_DONE, 0, 0) };
                    });
                }
            }
            ActionId::DeepSysOpt if !self.busy => {
                self.busy = true;
                self.status = "Running DNS Flush & DISM WinSxS cleanup...".into();
                let tx = self.tx.clone();
                let hwnd = self.hwnd as isize;
                thread::spawn(move || {
                    let msg = optimizer::deep_system_optimize();
                    let _ = tx.send(WorkerMsg::DeepSysOptimized(msg));
                    unsafe { PostMessageW(hwnd as HWND, WM_WORKER_DONE, 0, 0) };
                });
            }
            ActionId::RefreshProcs => {
                self.procs = sleeper::list_processes(&self.tracked_sleep);
                self.status = format!("Refreshed {} active processes.", self.procs.len());
            }
            ActionId::EcoSelected => {
                if let Some(p) = self.selected_proc().cloned() {
                    let enable = p.state != SleepState::EcoMode;
                    match sleeper::set_eco_mode(p.pid, enable, &mut self.tracked_sleep) {
                        Ok(()) => {
                            self.status = format!("{} Eco Mode for {} (PID {}).", if enable { "Enabled" } else { "Disabled" }, p.name, p.pid);
                            self.procs = sleeper::list_processes(&self.tracked_sleep);
                        }
                        Err(e) => self.status = format!("{}: {e}", p.name),
                    }
                }
            }
            ActionId::SleepSelected => {
                if let Some(p) = self.selected_proc().cloned() {
                    match sleeper::set_suspended(p.pid, true, &p.name, &mut self.tracked_sleep) {
                        Ok(()) => {
                            self.status = format!("Suspended {} (PID {}). Click Wake to resume.", p.name, p.pid);
                            self.procs = sleeper::list_processes(&self.tracked_sleep);
                        }
                        Err(e) => self.status = format!("{}: {e}", p.name),
                    }
                }
            }
            ActionId::WakeSelected => {
                if let Some(p) = self.selected_proc().cloned() {
                    sleeper::wake_pid(p.pid, &mut self.tracked_sleep);
                    self.procs = sleeper::list_processes(&self.tracked_sleep);
                    self.status = format!("Woke up {} (PID {}).", p.name, p.pid);
                }
            }
            ActionId::WakeAll => {
                let n = sleeper::wake_all(&mut self.tracked_sleep);
                self.procs = sleeper::list_processes(&self.tracked_sleep);
                self.status = format!("Woke up {n} sleeping/throttled processes.");
            }
            ActionId::TrimRam if !self.busy => {
                self.busy = true;
                self.status = "Trimming background working sets...".into();
                let game_pid = self.selected_game_pid;
                let tx = self.tx.clone();
                let hwnd = self.hwnd as isize;
                thread::spawn(move || {
                    let (trimmed, freed) = booster::trim_ram(game_pid);
                    let _ = tx.send(WorkerMsg::Trimmed(trimmed, freed));
                    unsafe { PostMessageW(hwnd as HWND, WM_WORKER_DONE, 0, 0) };
                });
            }
            ActionId::ToggleBoost if !self.busy => {
                self.busy = true;
                let active = self.boost.active;
                let mut boost = self.boost.clone();
                let mut tracked = self.tracked_sleep.clone();
                let game_pid = self.selected_game_pid;
                let tx = self.tx.clone();
                let hwnd = self.hwnd as isize;
                self.status = if active { "Disabling Game Boost and restoring system...".into() } else { "Activating Game Boost...".into() };
                thread::spawn(move || {
                    if active {
                        booster::disable_boost(&mut boost, &mut tracked);
                        let _ = tx.send(WorkerMsg::BoostDisabled(boost, tracked));
                    } else {
                        booster::enable_boost(&mut boost, game_pid, &mut tracked);
                        let _ = tx.send(WorkerMsg::BoostEnabled(boost, tracked));
                    }
                    unsafe { PostMessageW(hwnd as HWND, WM_WORKER_DONE, 0, 0) };
                });
            }
            ActionId::ToggleHud => {
                if self.hud.active {
                    self.hud.stop();
                    self.status = "Game HUD Overlay OFF.".into();
                } else {
                    self.hud.start();
                    self.status = if HudController::rtss_running() {
                        "Game HUD Overlay ON (top-right + RivaTuner RTSS OSD active).".into()
                    } else if HudController::is_elevated() {
                        "Game HUD Overlay ON (top-right corner, live ETW Game FPS active).".into()
                    } else {
                        "Game HUD Overlay ON (top-right) — run as Admin or open RivaTuner (RTSS) for live FPS.".into()
                    };
                }
            }
            ActionId::RefreshVram => {
                self.refresh_vram_async();
                self.status = "Refreshing live GPU & per-process VRAM stats...".into();
            }
            ActionId::ToggleVramFocus if !self.busy => {
                self.busy = true;
                let active = self.vram_focus.active;
                let mut vf = self.vram_focus.clone();
                let mut tracked = self.tracked_sleep.clone();
                let adapter = self.vram_adapter.clone();
                let tx = self.tx.clone();
                let hwnd = self.hwnd as isize;
                self.status = if active {
                    "Disabling VRAM Focus and restoring GPU priorities...".into()
                } else {
                    "Activating dynamic VRAM Focus for your GPU...".into()
                };
                thread::spawn(move || {
                    if active {
                        vram::disable_vram_focus(&mut vf, &mut tracked);
                        let snap = vram::collect_snapshot(&adapter, &vf, &tracked);
                        let _ = tx.send(WorkerMsg::VramFocusDisabled(vf, tracked, snap));
                    } else {
                        vram::enable_vram_focus(&mut vf, &mut tracked);
                        let snap = vram::collect_snapshot(&adapter, &vf, &tracked);
                        let _ = tx.send(WorkerMsg::VramFocusEnabled(vf, tracked, snap));
                    }
                    unsafe { PostMessageW(hwnd as HWND, WM_WORKER_DONE, 0, 0) };
                });
            }
            ActionId::ReclaimVramNow if !self.busy => {
                self.busy = true;
                self.status = "Reclaiming background GPU priority, occluded windows & standby memory...".into();
                let adapter = self.vram_adapter.clone();
                let excl = self.vram_focus.active_game_pid.or_else(|| self.vram_focus.pinned_game.as_ref().map(|g| g.0));
                let vf = self.vram_focus.clone();
                let mut tracked = self.tracked_sleep.clone();
                let tx = self.tx.clone();
                let hwnd = self.hwnd as isize;
                thread::spawn(move || {
                    let (n, min_c, ram_freed) = vram::reclaim_background_now(&adapter, excl, &mut tracked);
                    let snap = vram::collect_snapshot(&adapter, &vf, &tracked);
                    let _ = tx.send(WorkerMsg::VramReclaimed(n, min_c, ram_freed, snap));
                    unsafe { PostMessageW(hwnd as HWND, WM_WORKER_DONE, 0, 0) };
                });
            }
            ActionId::ToggleVramAutoSwitch => {
                self.vram_focus.auto_switch_game = !self.vram_focus.auto_switch_game;
                self.status = if self.vram_focus.auto_switch_game {
                    "Game Switch: Auto-Follow ON — focus automatically transfers if you launch another game.".into()
                } else {
                    "Game Switch: Strict Target — priority stays locked to your selected game.".into()
                };
            }
            ActionId::ToggleVramAutoMin => {
                self.vram_focus.auto_minimize_bg = !self.vram_focus.auto_minimize_bg;
                self.status = format!("Auto-Minimize heavy background windows on game focus: {}", if self.vram_focus.auto_minimize_bg { "ON" } else { "OFF" });
            }
            ActionId::ToggleVramPauseWall => {
                self.vram_focus.pause_wallpaper = !self.vram_focus.pause_wallpaper;
                self.status = format!("Auto-Pause Live Wallpaper during VRAM Focus: {}", if self.vram_focus.pause_wallpaper { "ON" } else { "OFF" });
            }
            ActionId::RestoreDefaults => {
                self.hud.stop();
                vram::disable_vram_focus(&mut self.vram_focus, &mut self.tracked_sleep);
                booster::disable_boost(&mut self.boost, &mut self.tracked_sleep);
                let n = sleeper::wake_all(&mut self.tracked_sleep);
                self.procs = sleeper::list_processes(&self.tracked_sleep);
                self.status = format!("Restored power plan and woke {n} processes.");
            }
            _ => {}
        }
        unsafe { InvalidateRect(self.hwnd, null(), 0) };
    }

    fn start_smart_scan(&mut self, letter: char) {
        self.busy = true;
        self.cleaner_view = CleanerView::FolderScan;
        self.smart_items.clear();
        self.smart_progress = None;
        self.scroll_y = 0;
        self.status = format!("Smart scanning {letter}:\\ for safe-to-delete junk...");
        let tx = self.tx.clone();
        let hwnd = self.hwnd as isize;
        thread::spawn(move || {
            let mut last = None;
            cleaner::smart_analyze_drive(letter, |prog| {
                last = Some(prog.clone());
                let _ = tx.send(WorkerMsg::SmartProgressMsg(prog));
                unsafe { PostMessageW(hwnd as HWND, WM_WORKER_DONE, 0, 0) };
            });
            if let Some(final_prog) = last {
                let _ = tx.send(WorkerMsg::SmartDone(final_prog));
                unsafe { PostMessageW(hwnd as HWND, WM_WORKER_DONE, 0, 0) };
            }
        });
    }

    fn selected_proc(&self) -> Option<&ProcessEntry> {
        self.selected_proc_idx.and_then(|i| self.procs.get(i))
    }

    fn refresh_vram_async(&mut self) {
        if self.vram_sampling {
            return;
        }
        self.vram_sampling = true;
        let adapter = self.vram_adapter.clone();
        let vf = self.vram_focus.clone();
        let tracked = self.tracked_sleep.clone();
        let tx = self.tx.clone();
        let hwnd = self.hwnd as isize;
        thread::spawn(move || {
            let snap = vram::collect_snapshot(&adapter, &vf, &tracked);
            let _ = tx.send(WorkerMsg::VramSampled(snap));
            unsafe { PostMessageW(hwnd as HWND, WM_WORKER_DONE, 0, 0) };
        });
    }

    fn apply_vram_snapshot(&mut self, snap: VramSnapshot) {
        self.vram_cached_by_pid.clear();
        for p in &snap.procs {
            if p.dedicated_bytes > 0 {
                self.vram_cached_by_pid.insert(p.pid, p.dedicated_bytes);
            }
        }
        self.vram_snap = snap;
    }

    fn poll_worker(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                WorkerMsg::Analyzed(cats) => {
                    self.busy = false;
                    let total: u64 = cats.iter().filter(|c| c.checked).map(|c| c.bytes).sum();
                    let files: u64 = cats.iter().filter(|c| c.checked).map(|c| c.files).sum();
                    self.categories = cats;
                    self.status = format!("Analyze complete: {} across {files} selected files.", format_bytes(total));
                }
                WorkerMsg::Cleaned(cats, r) => {
                    self.busy = false;
                    self.categories = cats;
                    self.status = format!("Cleaned {} ({} files deleted, {} locked skipped).", format_bytes(r.freed_bytes), r.deleted_files, r.skipped_locked);
                }
                WorkerMsg::SmartProgressMsg(prog) => {
                    self.smart_items = prog.items.clone();
                    let total_b: u64 = self.smart_items.iter().map(|i| i.bytes).sum();
                    self.status = format!("Scanning [{}/{}] {} — {} found", prog.done_top_dirs, prog.total_top_dirs, prog.current_folder, format_bytes(total_b));
                    self.smart_progress = Some(prog);
                }
                WorkerMsg::SmartDone(prog) => {
                    self.busy = false;
                    self.smart_items = prog.items.clone();
                    let total_b: u64 = self.smart_items.iter().map(|i| i.bytes).sum();
                    self.status = format!("Smart scan {}: complete — {} items ({}) safe to clean.", self.scan_drive, self.smart_items.len(), format_bytes(total_b));
                    self.smart_progress = Some(prog);
                }
                WorkerMsg::SmartCleaned(items, r) => {
                    self.busy = false;
                    self.smart_items = items;
                    self.status = format!("Cleaned {} ({} files deleted, {} locked skipped).", format_bytes(r.freed_bytes), r.deleted_files, r.skipped_locked);
                }
                WorkerMsg::Trimmed(trimmed, freed) => {
                    self.busy = false;
                    self.ram = booster::ram_status();
                    self.status = format!("Trimmed {trimmed} processes — {} available RAM gained.", format_bytes(freed));
                }
                WorkerMsg::DriveOptimized(idx, msg) => {
                    self.busy = false;
                    if let Some(d) = self.drives.get_mut(idx) {
                        d.status = msg.clone();
                    }
                    self.status = msg;
                }
                WorkerMsg::DeepSysOptimized(msg) => {
                    self.busy = false;
                    self.status = msg;
                }
                WorkerMsg::BoostEnabled(boost, tracked) => {
                    self.busy = false;
                    self.boost = boost;
                    self.tracked_sleep = tracked;
                    self.ram = booster::ram_status();
                    self.procs = sleeper::list_processes(&self.tracked_sleep);
                    let standby = if self.boost.standby_purged {
                        format!("standby purged ({})", format_bytes(self.boost.last_freed_bytes))
                    } else {
                        "standby purge skipped (needs Admin)".into()
                    };
                    self.status = format!("Game Boost ACTIVE — {standby}, {} apps auto-wake on Alt+Tab.", self.boost.auto_eco_apps.len());
                }
                WorkerMsg::BoostDisabled(boost, tracked) => {
                    self.busy = false;
                    self.boost = boost;
                    self.tracked_sleep = tracked;
                    self.ram = booster::ram_status();
                    self.procs = sleeper::list_processes(&self.tracked_sleep);
                    self.status = "Game Boost OFF — power plan and background apps restored.".into();
                }
                WorkerMsg::VramSampled(snap) => {
                    self.vram_sampling = false;
                    self.apply_vram_snapshot(snap);
                }
                WorkerMsg::VramFocusEnabled(vf, tracked, snap) => {
                    self.busy = false;
                    self.vram_sampling = false;
                    self.status = vf.status_note.clone();
                    self.vram_focus = vf;
                    self.tracked_sleep = tracked;
                    self.apply_vram_snapshot(snap);
                }
                WorkerMsg::VramFocusDisabled(vf, tracked, snap) => {
                    self.busy = false;
                    self.vram_sampling = false;
                    self.status = vf.status_note.clone();
                    self.vram_focus = vf;
                    self.tracked_sleep = tracked;
                    self.apply_vram_snapshot(snap);
                }
                WorkerMsg::VramReclaimed(n, min_cnt, ram_freed, snap) => {
                    self.busy = false;
                    self.vram_sampling = false;
                    self.ram = booster::ram_status();
                    self.apply_vram_snapshot(snap);
                    self.status = format!("Reclaimed {n} background GPU apps ({min_cnt} minimized) & {} standby RAM.", format_bytes(ram_freed));
                }
            }
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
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
            0, 0, 0, DEFAULT_CHARSET as u32, OUT_DEFAULT_PRECIS as u32, CLIP_DEFAULT_PRECIS as u32, CLEARTYPE_QUALITY as u32, DEFAULT_PITCH as u32, face.as_ptr(),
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
    state.hits.push(HitBox { rect: r, action });
}

fn paint(state: &mut AppState, hdc: HDC, rc: RECT) {
    state.hits.clear();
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
    draw_text(hdc, "YuukaaCleaner", RECT { left: state.s(16), top: state.s(12), right: rail_w - 8, bottom: state.s(40) }, C_TEXT, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

    let tabs = [
        ("Analyze & Clean", Tab::Cleaner, ActionId::TabCleaner),
        ("Optimize & Defrag", Tab::Optimize, ActionId::TabOptimize),
        ("App Sleeper", Tab::Sleeper, ActionId::TabSleeper),
        ("Game Boost", Tab::Booster, ActionId::TabBooster),
        ("VRAM Focus", Tab::VramFocus, ActionId::TabVramFocus),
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
        state.hits.push(HitBox { rect: tr, action: *act });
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
    let vram_strip = if state.vram_snap.adapter.dedicated_total_bytes > 0 {
        format!(
            "   |   VRAM: {} / {}",
            format_bytes(state.vram_snap.dedicated_used_bytes),
            format_bytes(state.vram_snap.adapter.dedicated_total_bytes)
        )
    } else {
        String::new()
    };
    let ram_txt = format!(
        "RAM: {} / {} ({}%)   |   Boost: {}{vram_strip}{}",
        format_bytes(state.ram.used_bytes()),
        format_bytes(state.ram.total_bytes),
        state.ram.load_pct,
        if state.boost.active { "ACTIVE" } else { "OFF" },
        if state.vram_focus.active { "   |   VRAM Focus: ON" } else { "" }
    );
    unsafe { SelectObject(hdc, f_mono) };
    draw_text(hdc, &ram_txt, RECT { left: rail_w + state.s(16), top: 0, right: w - state.s(16), bottom: top_h }, if state.boost.active || state.vram_focus.active { C_GREEN } else { C_TEXT }, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

    // Main Content Area
    let body = RECT { left: rail_w + state.s(16), top: top_h + state.s(14), right: w - state.s(16), bottom: h - bot_h - state.s(10) };
    match state.tab {
        Tab::Cleaner => paint_cleaner(state, hdc, body, f_ui, f_bold, f_mono, f_small),
        Tab::Optimize => paint_optimize(state, hdc, body, f_ui, f_bold, f_mono, f_small),
        Tab::Sleeper => paint_sleeper(state, hdc, body, f_ui, f_bold, f_mono, f_small),
        Tab::Booster => paint_booster(state, hdc, body, f_ui, f_bold, f_mono, f_small),
        Tab::VramFocus => paint_vram_focus(state, hdc, body, f_ui, f_bold, f_mono, f_small),
        Tab::About => paint_about(state, hdc, body, f_ui, f_bold, f_title),
    }

    // Bottom Status Bar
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

fn paint_cleaner(state: &mut AppState, hdc: HDC, b: RECT, f_ui: HFONT, f_bold: HFONT, f_mono: HFONT, f_small: HFONT) {
    let bh = state.s(30);
    let y0 = b.top;
    draw_button(state, hdc, RECT { left: b.left, top: y0, right: b.left + state.s(105), bottom: y0 + bh }, "Categories", ActionId::ViewCategories, state.cleaner_view == CleanerView::Categories, f_ui);
    draw_button(state, hdc, RECT { left: b.left + state.s(112), top: y0, right: b.left + state.s(260), bottom: y0 + bh }, "Smart Drive Analyzer", ActionId::ViewFolderScan, state.cleaner_view == CleanerView::FolderScan, f_ui);

    if state.cleaner_view == CleanerView::Categories {
        draw_button(state, hdc, RECT { left: b.right - state.s(230), top: y0, right: b.right - state.s(120), bottom: y0 + bh }, "Analyze", ActionId::AnalyzeCats, false, f_bold);
        draw_button(state, hdc, RECT { left: b.right - state.s(112), top: y0, right: b.right, bottom: y0 + bh }, "Clean Selected", ActionId::CleanCats, true, f_bold);

        let tbl = RECT { left: b.left, top: y0 + bh + state.s(12), right: b.right, bottom: b.bottom };
        fill_rect(hdc, tbl, C_SURFACE);
        stroke_rect(hdc, tbl, C_BORDER);

        let row_h = state.s(38);
        let cats_len = state.categories.len();
        let max_rows = ((tbl.bottom - tbl.top - 8) / row_h).max(1) as usize;
        let start = (state.scroll_y.max(0) as usize).min(cats_len.saturating_sub(1));
        for (vis_idx, i) in (start..cats_len).take(max_rows).enumerate() {
            let ry = tbl.top + state.s(4) + vis_idx as i32 * row_h;
            let rr = RECT { left: tbl.left + 1, top: ry, right: tbl.right - state.s(10), bottom: ry + row_h };
            if vis_idx % 2 == 1 {
                fill_rect(hdc, rr, C_ROW_ALT);
            }
            let c = &state.categories[i];
            let cb = RECT { left: rr.left + state.s(12), top: ry + state.s(11), right: rr.left + state.s(28), bottom: ry + state.s(27) };
            fill_rect(hdc, cb, if c.checked { C_ACCENT } else { C_BG });
            stroke_rect(hdc, cb, C_BORDER);
            if c.checked {
                unsafe { SelectObject(hdc, f_bold) };
                draw_text(hdc, "x", cb, C_TEXT, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }
            unsafe { SelectObject(hdc, f_bold) };
            draw_text(hdc, c.name, RECT { left: rr.left + state.s(38), top: ry + 2, right: rr.right - state.s(200), bottom: ry + state.s(20) }, C_TEXT, DT_LEFT | DT_SINGLELINE);
            unsafe { SelectObject(hdc, f_small) };
            draw_text(hdc, c.detail, RECT { left: rr.left + state.s(38), top: ry + state.s(19), right: rr.right - state.s(200), bottom: ry + row_h }, C_MUTED, DT_LEFT | DT_SINGLELINE);
            unsafe { SelectObject(hdc, f_mono) };
            let sz = format!("{} ({} files)", format_bytes(c.bytes), c.files);
            draw_text(hdc, &sz, RECT { left: rr.right - state.s(195), top: ry, right: rr.right - state.s(10), bottom: ry + row_h }, if c.bytes > 0 { C_AMBER } else { C_MUTED }, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
            state.row_rects.push((rr, i));
        }
        draw_scrollbar(hdc, tbl, cats_len, max_rows, start, state.s(6));
    } else {
        draw_button(state, hdc, RECT { left: b.right - state.s(216), top: y0, right: b.right - state.s(112), bottom: y0 + bh }, "Scan Drive", ActionId::ScanSelectedDrive, true, f_bold);
        draw_button(state, hdc, RECT { left: b.right - state.s(104), top: y0, right: b.right, bottom: y0 + bh }, "Clean Found", ActionId::CleanSmartFound, false, f_bold);

        // Partition selector strip (C:, D:, E:, F:, G:, ...)
        let py = y0 + bh + state.s(8);
        let drives: Vec<char> = state.drives.iter().map(|d| d.letter).collect();
        for (idx, ch) in drives.iter().enumerate() {
            let x = b.left + idx as i32 * state.s(46);
            if x + state.s(42) > b.right {
                break;
            }
            draw_button(state, hdc, RECT { left: x, top: py, right: x + state.s(40), bottom: py + state.s(26) }, &format!("{ch}:"), ActionId::SelectScanDrive(*ch), state.scan_drive == *ch, f_bold);
        }

        let mut tbl_top = py + state.s(34);
        if state.busy {
            let bar_rc = RECT { left: b.left, top: tbl_top, right: b.right, bottom: tbl_top + state.s(26) };
            fill_rect(hdc, bar_rc, C_SURFACE);
            stroke_rect(hdc, bar_rc, C_BORDER);
            let spin = ["|", "/", "-", "\\"][state.anim_tick % 4];
            let (pct, label) = match state.smart_progress {
                Some(ref p) => {
                    let pct = ((p.done_top_dirs * 100) / p.total_top_dirs.max(1)).min(100) as i32;
                    (pct, format!("[{spin}] Scanning {}: ({}/{} • {} dirs) — {}", state.scan_drive, p.done_top_dirs, p.total_top_dirs, p.scanned_dirs, p.current_folder))
                }
                None => (((state.anim_tick * 7) % 100) as i32, format!("[{spin}] Starting smart scan on {}:\\...", state.scan_drive)),
            };
            let fill_w = ((bar_rc.right - bar_rc.left - 2) * pct.max(4)) / 100;
            fill_rect(hdc, RECT { left: bar_rc.left + 1, top: bar_rc.bottom - state.s(4), right: bar_rc.left + 1 + fill_w, bottom: bar_rc.bottom - 1 }, C_ACCENT);
            unsafe { SelectObject(hdc, f_small) };
            draw_text(hdc, &label, RECT { left: bar_rc.left + state.s(8), top: bar_rc.top, right: bar_rc.right - state.s(8), bottom: bar_rc.bottom - state.s(4) }, C_AMBER, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            tbl_top += state.s(32);
        }

        let tbl = RECT { left: b.left, top: tbl_top, right: b.right, bottom: b.bottom };
        fill_rect(hdc, tbl, C_SURFACE);
        stroke_rect(hdc, tbl, C_BORDER);

        if state.smart_items.is_empty() && !state.busy {
            unsafe { SelectObject(hdc, f_ui) };
            draw_text(hdc, "Pick a partition (C:, D:, E:, ...) above and click 'Scan Drive' to find safe temporary/cache/log junk.", tbl, C_MUTED, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        } else {
            let row_h = state.s(34);
            let max_rows = ((tbl.bottom - tbl.top - 8) / row_h).max(1) as usize;
            let start = (state.scroll_y.max(0) as usize).min(state.smart_items.len().saturating_sub(1));
            for (vis_idx, i) in (start..state.smart_items.len()).take(max_rows).enumerate() {
                let item = &state.smart_items[i];
                let ry = tbl.top + 4 + vis_idx as i32 * row_h;
                let rr = RECT { left: tbl.left + 1, top: ry, right: tbl.right - state.s(10), bottom: ry + row_h };
                if vis_idx % 2 == 1 {
                    fill_rect(hdc, rr, C_ROW_ALT);
                }
                let cb = RECT { left: rr.left + state.s(10), top: ry + state.s(9), right: rr.left + state.s(26), bottom: ry + state.s(25) };
                fill_rect(hdc, cb, if item.checked { C_ACCENT } else { C_BG });
                stroke_rect(hdc, cb, C_BORDER);
                if item.checked {
                    unsafe { SelectObject(hdc, f_bold) };
                    draw_text(hdc, "x", cb, C_TEXT, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                }
                unsafe { SelectObject(hdc, f_ui) };
                let ptxt = item.path.to_string_lossy();
                draw_text(hdc, &ptxt, RECT { left: rr.left + state.s(34), top: ry + 2, right: rr.right - state.s(110), bottom: ry + state.s(18) }, C_TEXT, DT_LEFT | DT_SINGLELINE);
                unsafe { SelectObject(hdc, f_small) };
                draw_text(hdc, item.reason, RECT { left: rr.left + state.s(34), top: ry + state.s(17), right: rr.right - state.s(110), bottom: ry + row_h }, C_MUTED, DT_LEFT | DT_SINGLELINE);
                unsafe { SelectObject(hdc, f_mono) };
                draw_text(hdc, &format_bytes(item.bytes), RECT { left: rr.right - state.s(105), top: ry, right: rr.right - state.s(8), bottom: ry + row_h }, C_AMBER, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
                state.row_rects.push((rr, i));
            }
            draw_scrollbar(hdc, tbl, state.smart_items.len(), max_rows, start, state.s(6));
        }
    }
}

fn paint_sleeper(state: &mut AppState, hdc: HDC, b: RECT, f_ui: HFONT, f_bold: HFONT, f_mono: HFONT, _f_small: HFONT) {
    let bh = state.s(30);
    let y0 = b.top;
    draw_button(state, hdc, RECT { left: b.left, top: y0, right: b.left + state.s(82), bottom: y0 + bh }, "Refresh", ActionId::RefreshProcs, false, f_ui);
    draw_button(state, hdc, RECT { left: b.left + state.s(88), top: y0, right: b.left + state.s(176), bottom: y0 + bh }, "Eco Mode", ActionId::EcoSelected, false, f_bold);
    draw_button(state, hdc, RECT { left: b.left + state.s(182), top: y0, right: b.left + state.s(264), bottom: y0 + bh }, "Sleep", ActionId::SleepSelected, true, f_bold);
    draw_button(state, hdc, RECT { left: b.left + state.s(270), top: y0, right: b.left + state.s(344), bottom: y0 + bh }, "Wake", ActionId::WakeSelected, false, f_ui);
    draw_button(state, hdc, RECT { left: b.right - state.s(92), top: y0, right: b.right, bottom: y0 + bh }, "Wake All", ActionId::WakeAll, false, f_bold);

    let tbl = RECT { left: b.left, top: y0 + bh + state.s(12), right: b.right, bottom: b.bottom };
    fill_rect(hdc, tbl, C_SURFACE);
    stroke_rect(hdc, tbl, C_BORDER);

    let row_h = state.s(26);
    let max_rows = ((tbl.bottom - tbl.top - 8) / row_h).max(1) as usize;
    let start = (state.scroll_y.max(0) as usize).min(state.procs.len().saturating_sub(1));
    for (vis_idx, p) in state.procs.iter().skip(start).take(max_rows).enumerate() {
        let abs_idx = start + vis_idx;
        let ry = tbl.top + 4 + vis_idx as i32 * row_h;
        let rr = RECT { left: tbl.left + 1, top: ry, right: tbl.right - 1, bottom: ry + row_h };
        if state.selected_proc_idx == Some(abs_idx) {
            fill_rect(hdc, rr, C_SEL);
        } else if vis_idx % 2 == 1 {
            fill_rect(hdc, rr, C_ROW_ALT);
        }
        unsafe { SelectObject(hdc, f_ui) };
        let name_col = if p.protected { C_MUTED } else { C_TEXT };
        let name_txt = if p.protected { format!("{} [System]", p.name) } else { p.name.clone() };
        draw_text(hdc, &name_txt, RECT { left: rr.left + state.s(10), top: ry, right: rr.right - state.s(240), bottom: ry + row_h }, name_col, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

        unsafe { SelectObject(hdc, f_mono) };
        draw_text(hdc, &format!("PID {}", p.pid), RECT { left: rr.right - state.s(235), top: ry, right: rr.right - state.s(155), bottom: ry + row_h }, C_MUTED, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
        draw_text(hdc, &format_bytes(p.ram_bytes), RECT { left: rr.right - state.s(150), top: ry, right: rr.right - state.s(75), bottom: ry + row_h }, C_TEXT, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);

        let st_col = match p.state {
            SleepState::Running => C_MUTED,
            SleepState::EcoMode => C_AMBER,
            SleepState::Suspended => C_RED,
        };
        draw_text(hdc, p.state.label(), RECT { left: rr.right - state.s(70), top: ry, right: rr.right - state.s(8), bottom: ry + row_h }, st_col, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
        state.row_rects.push((rr, abs_idx));
    }
    draw_scrollbar(hdc, tbl, state.procs.len(), max_rows, start, state.s(6));
}

fn paint_booster(state: &mut AppState, hdc: HDC, b: RECT, f_ui: HFONT, f_bold: HFONT, f_mono: HFONT, f_small: HFONT) {
    let box_rc = RECT { left: b.left, top: b.top, right: b.right, bottom: b.top + state.s(110) };
    fill_rect(hdc, box_rc, C_SURFACE);
    stroke_rect(hdc, box_rc, C_BORDER);

    unsafe { SelectObject(hdc, f_bold) };
    let boost_lbl = if state.boost.active { "GAME BOOST: ACTIVE (High Performance + Background Eco)" } else { "GAME BOOST: STANDBY" };
    draw_text(hdc, boost_lbl, RECT { left: box_rc.left + state.s(14), top: box_rc.top + state.s(12), right: box_rc.right - state.s(14), bottom: box_rc.top + state.s(34) }, if state.boost.active { C_GREEN } else { C_TEXT }, DT_LEFT | DT_SINGLELINE);

    // RAM bar
    let bar_bg = RECT { left: box_rc.left + state.s(14), top: box_rc.top + state.s(40), right: box_rc.right - state.s(14), bottom: box_rc.top + state.s(54) };
    fill_rect(hdc, bar_bg, C_BG);
    stroke_rect(hdc, bar_bg, C_BORDER);
    let pct = state.ram.load_pct.min(100) as i32;
    let fill_w = ((bar_bg.right - bar_bg.left) * pct) / 100;
    fill_rect(hdc, RECT { left: bar_bg.left + 1, top: bar_bg.top + 1, right: (bar_bg.left + fill_w).max(bar_bg.left + 2), bottom: bar_bg.bottom - 1 }, if pct > 80 { C_RED } else { C_ACCENT });

    let bh = state.s(30);
    let by = box_rc.top + state.s(66);
    draw_button(state, hdc, RECT { left: box_rc.left + state.s(14), top: by, right: box_rc.left + state.s(164), bottom: by + bh }, if state.boost.active { "Disable Boost" } else { "Enable Game Boost" }, ActionId::ToggleBoost, true, f_bold);
    draw_button(state, hdc, RECT { left: box_rc.left + state.s(174), top: by, right: box_rc.left + state.s(284), bottom: by + bh }, "Trim RAM Now", ActionId::TrimRam, false, f_ui);
    draw_button(state, hdc, RECT { left: box_rc.left + state.s(294), top: by, right: box_rc.left + state.s(446), bottom: by + bh }, if state.hud.active { "HUD Overlay: ON" } else { "HUD Overlay: OFF" }, ActionId::ToggleHud, state.hud.active, f_bold);

    unsafe { SelectObject(hdc, f_small) };
    let target_txt = match state.selected_game_pid.and_then(|pid| state.procs.iter().find(|p| p.pid == pid)) {
        Some(p) => format!("Target Game Priority: {} (PID {}) — click any row below to change", p.name, p.pid),
        None => "Target Game Priority: None selected (optional — click a process below)".into(),
    };
    draw_text(hdc, &target_txt, RECT { left: b.left, top: box_rc.bottom + state.s(12), right: b.right, bottom: box_rc.bottom + state.s(32) }, C_MUTED, DT_LEFT | DT_SINGLELINE);

    let tbl = RECT { left: b.left, top: box_rc.bottom + state.s(36), right: b.right, bottom: b.bottom };
    fill_rect(hdc, tbl, C_SURFACE);
    stroke_rect(hdc, tbl, C_BORDER);
    let row_h = state.s(26);
    let max_rows = ((tbl.bottom - tbl.top - 8) / row_h).max(1) as usize;
    let start = (state.scroll_y.max(0) as usize).min(state.procs.len().saturating_sub(1));
    for (vis_idx, p) in state.procs.iter().skip(start).take(max_rows).enumerate() {
        let abs_idx = start + vis_idx;
        let ry = tbl.top + 4 + vis_idx as i32 * row_h;
        let rr = RECT { left: tbl.left + 1, top: ry, right: tbl.right - 1, bottom: ry + row_h };
        if state.selected_game_pid == Some(p.pid) {
            fill_rect(hdc, rr, C_SEL);
        } else if vis_idx % 2 == 1 {
            fill_rect(hdc, rr, C_ROW_ALT);
        }
        unsafe { SelectObject(hdc, f_ui) };
        draw_text(hdc, &p.name, RECT { left: rr.left + state.s(10), top: ry, right: rr.right - state.s(160), bottom: ry + row_h }, if p.protected { C_MUTED } else { C_TEXT }, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        unsafe { SelectObject(hdc, f_mono) };
        draw_text(hdc, &format_bytes(p.ram_bytes), RECT { left: rr.right - state.s(150), top: ry, right: rr.right - state.s(10), bottom: ry + row_h }, C_TEXT, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
        state.row_rects.push((rr, abs_idx));
    }
}

fn paint_vram_focus(state: &mut AppState, hdc: HDC, b: RECT, f_ui: HFONT, f_bold: HFONT, f_mono: HFONT, f_small: HFONT) {
    let box_rc = RECT { left: b.left, top: b.top, right: b.right, bottom: b.top + state.s(146) };
    fill_rect(hdc, box_rc, C_SURFACE);
    stroke_rect(hdc, box_rc, C_BORDER);

    let ad = &state.vram_snap.adapter;
    let total_vram = ad.dedicated_total_bytes.max(1);
    let used_vram = state.vram_snap.dedicated_used_bytes;
    let vram_pct = ((used_vram.saturating_mul(100)) / total_vram).min(100) as i32;
    let gpu_title = if ad.name.is_empty() { "No Discrete GPU Detected".into() } else { format!("{} — {} ({})", ad.vendor_label(), ad.name, format_bytes(ad.dedicated_total_bytes)) };
    let priv_tag = if state.vram_snap.elevated { "Admin Active" } else { "Standard User (Run as Admin for full control)" };

    unsafe { SelectObject(hdc, f_bold) };
    let hdr = if state.vram_focus.active {
        let tgt = if state.vram_focus.active_game_name.is_empty() { "Auto-Follow" } else { &state.vram_focus.active_game_name };
        format!("VRAM FOCUS: ACTIVE ({tgt})  |  {gpu_title}")
    } else {
        format!("VRAM FOCUS: STANDBY  |  {gpu_title}")
    };
    draw_text(hdc, &hdr, RECT { left: box_rc.left + state.s(14), top: box_rc.top + state.s(10), right: box_rc.right - state.s(14), bottom: box_rc.top + state.s(30) }, if state.vram_focus.active { C_GREEN } else { C_TEXT }, DT_LEFT | DT_SINGLELINE);

    // VRAM Usage Bar
    let bar_bg = RECT { left: box_rc.left + state.s(14), top: box_rc.top + state.s(34), right: box_rc.right - state.s(14), bottom: box_rc.top + state.s(48) };
    fill_rect(hdc, bar_bg, C_BG);
    stroke_rect(hdc, bar_bg, C_BORDER);
    let fill_w = ((bar_bg.right - bar_bg.left) * vram_pct) / 100;
    fill_rect(hdc, RECT { left: bar_bg.left + 1, top: bar_bg.top + 1, right: (bar_bg.left + fill_w).max(bar_bg.left + 2), bottom: bar_bg.bottom - 1 }, if vram_pct > 82 { C_RED } else { C_ACCENT });

    unsafe { SelectObject(hdc, f_small) };
    let mem_line = format!(
        "Dedicated VRAM: {} / {} ({vram_pct}%)   |   Shared GPU Mem: {}   |   {priv_tag}",
        format_bytes(used_vram),
        format_bytes(ad.dedicated_total_bytes),
        format_bytes(state.vram_snap.shared_used_bytes)
    );
    draw_text(hdc, &mem_line, RECT { left: box_rc.left + state.s(14), top: box_rc.top + state.s(52), right: box_rc.right - state.s(14), bottom: box_rc.top + state.s(68) }, C_MUTED, DT_LEFT | DT_SINGLELINE);

    let bh = state.s(28);
    let by1 = box_rc.top + state.s(74);
    draw_button(state, hdc, RECT { left: box_rc.left + state.s(14), top: by1, right: box_rc.left + state.s(176), bottom: by1 + bh }, if state.vram_focus.active { "Disable VRAM Focus" } else { "Enable VRAM Focus" }, ActionId::ToggleVramFocus, true, f_bold);
    draw_button(state, hdc, RECT { left: box_rc.left + state.s(184), top: by1, right: box_rc.left + state.s(348), bottom: by1 + bh }, "Reclaim BG VRAM Now", ActionId::ReclaimVramNow, false, f_ui);
    draw_button(state, hdc, RECT { left: box_rc.left + state.s(356), top: by1, right: box_rc.left + state.s(426), bottom: by1 + bh }, "Refresh", ActionId::RefreshVram, false, f_ui);
    let sw_lbl = if state.vram_focus.auto_switch_game { "Switch: Auto-Follow ON" } else { "Switch: Strict Pin" };
    draw_button(state, hdc, RECT { left: box_rc.left + state.s(434), top: by1, right: box_rc.right - state.s(14), bottom: by1 + bh }, sw_lbl, ActionId::ToggleVramAutoSwitch, state.vram_focus.auto_switch_game, f_small);

    let by2 = box_rc.top + state.s(108);
    let min_lbl = if state.vram_focus.auto_minimize_bg { "Auto-Minimize BG: ON" } else { "Auto-Minimize BG: OFF" };
    draw_button(state, hdc, RECT { left: box_rc.left + state.s(14), top: by2, right: box_rc.left + state.s(186), bottom: by2 + bh }, min_lbl, ActionId::ToggleVramAutoMin, state.vram_focus.auto_minimize_bg, f_small);
    let wall_lbl = if state.vram_focus.pause_wallpaper { "Pause Wallpaper: ON" } else { "Pause Wallpaper: OFF" };
    draw_button(state, hdc, RECT { left: box_rc.left + state.s(194), top: by2, right: box_rc.left + state.s(360), bottom: by2 + bh }, wall_lbl, ActionId::ToggleVramPauseWall, state.vram_focus.pause_wallpaper, f_small);

    let pin_txt = match &state.vram_focus.pinned_game {
        Some((pid, name)) => format!("Pinned: {name} (PID {pid}) — click row again to unpin"),
        None => "Pinned: None (Auto-Detect active game — click any row below to pin)".into(),
    };
    draw_text(hdc, &pin_txt, RECT { left: box_rc.left + state.s(370), top: by2, right: box_rc.right - state.s(12), bottom: by2 + bh }, C_MUTED, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

    // Table Header
    let hdr_y = box_rc.bottom + state.s(8);
    unsafe { SelectObject(hdc, f_small) };
    draw_text(hdc, "Process (sorted by Dedicated VRAM)", RECT { left: b.left + state.s(10), top: hdr_y, right: b.right - state.s(340), bottom: hdr_y + state.s(18) }, C_MUTED, DT_LEFT | DT_SINGLELINE);
    draw_text(hdc, "Role", RECT { left: b.right - state.s(335), top: hdr_y, right: b.right - state.s(250), bottom: hdr_y + state.s(18) }, C_MUTED, DT_LEFT | DT_SINGLELINE);
    draw_text(hdc, "PID", RECT { left: b.right - state.s(245), top: hdr_y, right: b.right - state.s(185), bottom: hdr_y + state.s(18) }, C_MUTED, DT_RIGHT | DT_SINGLELINE);
    draw_text(hdc, "VRAM", RECT { left: b.right - state.s(180), top: hdr_y, right: b.right - state.s(110), bottom: hdr_y + state.s(18) }, C_MUTED, DT_RIGHT | DT_SINGLELINE);
    draw_text(hdc, "Shared", RECT { left: b.right - state.s(105), top: hdr_y, right: b.right - state.s(58), bottom: hdr_y + state.s(18) }, C_MUTED, DT_RIGHT | DT_SINGLELINE);
    draw_text(hdc, "GPU", RECT { left: b.right - state.s(55), top: hdr_y, right: b.right - state.s(12), bottom: hdr_y + state.s(18) }, C_MUTED, DT_RIGHT | DT_SINGLELINE);

    let tbl = RECT { left: b.left, top: hdr_y + state.s(20), right: b.right, bottom: b.bottom };
    fill_rect(hdc, tbl, C_SURFACE);
    stroke_rect(hdc, tbl, C_BORDER);

    let row_h = state.s(25);
    let max_rows = ((tbl.bottom - tbl.top - 8) / row_h).max(1) as usize;
    let total = state.vram_snap.procs.len();
    let start = (state.scroll_y.max(0) as usize).min(total.saturating_sub(1));
    for (vis_idx, p) in state.vram_snap.procs.iter().skip(start).take(max_rows).enumerate() {
        let abs_idx = start + vis_idx;
        let ry = tbl.top + 4 + vis_idx as i32 * row_h;
        let rr = RECT { left: tbl.left + 1, top: ry, right: tbl.right - state.s(10), bottom: ry + row_h };
        let pinned = state.vram_focus.pinned_game.as_ref().is_some_and(|(id, _)| *id == p.pid);
        let auto_act = state.vram_focus.active_game_pid == Some(p.pid);
        if pinned || auto_act {
            fill_rect(hdc, rr, C_SEL);
        } else if vis_idx % 2 == 1 {
            fill_rect(hdc, rr, C_ROW_ALT);
        }

        let name_col = match p.role {
            vram::ProcGpuRole::Protected => C_MUTED,
            vram::ProcGpuRole::TargetGame | vram::ProcGpuRole::AutoGame => C_GREEN,
            _ => C_TEXT,
        };
        unsafe { SelectObject(hdc, f_ui) };
        draw_text(hdc, &p.name, RECT { left: rr.left + state.s(10), top: ry, right: rr.right - state.s(330), bottom: ry + row_h }, name_col, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

        unsafe { SelectObject(hdc, f_small) };
        let role_col = match p.role {
            vram::ProcGpuRole::TargetGame | vram::ProcGpuRole::AutoGame => C_GREEN,
            vram::ProcGpuRole::Browser | vram::ProcGpuRole::HeavyBackground => C_AMBER,
            _ => C_MUTED,
        };
        draw_text(hdc, p.role.label(), RECT { left: rr.right - state.s(325), top: ry, right: rr.right - state.s(240), bottom: ry + row_h }, role_col, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

        unsafe { SelectObject(hdc, f_mono) };
        draw_text(hdc, &format!("{}", p.pid), RECT { left: rr.right - state.s(235), top: ry, right: rr.right - state.s(175), bottom: ry + row_h }, C_MUTED, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
        let ded_txt = if p.dedicated_bytes > 0 { format_bytes(p.dedicated_bytes) } else { "-".into() };
        draw_text(hdc, &ded_txt, RECT { left: rr.right - state.s(170), top: ry, right: rr.right - state.s(100), bottom: ry + row_h }, if p.dedicated_bytes >= 100 * 1024 * 1024 { C_AMBER } else { C_TEXT }, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
        let shd_txt = if p.shared_bytes > 0 { format_bytes(p.shared_bytes) } else { "-".into() };
        draw_text(hdc, &shd_txt, RECT { left: rr.right - state.s(95), top: ry, right: rr.right - state.s(48), bottom: ry + row_h }, C_MUTED, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
        let gp_col = match p.gpu_prio {
            Some(4 | 5) => C_GREEN,
            Some(0 | 1) => C_AMBER,
            _ => C_MUTED,
        };
        draw_text(hdc, vram::gpu_prio_label(p.gpu_prio), RECT { left: rr.right - state.s(46), top: ry, right: rr.right - state.s(4), bottom: ry + row_h }, gp_col, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
        state.row_rects.push((rr, abs_idx));
    }
    draw_scrollbar(hdc, tbl, total, max_rows, start, state.s(6));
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

fn paint_optimize(state: &mut AppState, hdc: HDC, b: RECT, f_ui: HFONT, f_bold: HFONT, f_mono: HFONT, _f_small: HFONT) {
    let bh = state.s(30);
    let y0 = b.top;
    draw_button(state, hdc, RECT { left: b.left, top: y0, right: b.left + state.s(95), bottom: y0 + bh }, "Refresh", ActionId::RefreshDrives, false, f_ui);
    draw_button(state, hdc, RECT { left: b.left + state.s(103), top: y0, right: b.left + state.s(268), bottom: y0 + bh }, "Optimize Selected Drive", ActionId::OptimizeDrive, true, f_bold);
    draw_button(state, hdc, RECT { left: b.right - state.s(225), top: y0, right: b.right, bottom: y0 + bh }, "Deep System Optimize (DISM)", ActionId::DeepSysOpt, false, f_bold);

    let tbl = RECT { left: b.left, top: y0 + bh + state.s(12), right: b.right, bottom: b.bottom };
    fill_rect(hdc, tbl, C_SURFACE);
    stroke_rect(hdc, tbl, C_BORDER);

    let row_h = state.s(34);
    for (i, d) in state.drives.iter().enumerate() {
        let ry = tbl.top + 4 + i as i32 * row_h;
        if ry + row_h > tbl.bottom {
            break;
        }
        let rr = RECT { left: tbl.left + 1, top: ry, right: tbl.right - 1, bottom: ry + row_h };
        if state.selected_drive_idx == Some(i) {
            fill_rect(hdc, rr, C_SEL);
        } else if i % 2 == 1 {
            fill_rect(hdc, rr, C_ROW_ALT);
        }
        unsafe { SelectObject(hdc, f_bold) };
        draw_text(hdc, &format!("Drive {}:", d.letter), RECT { left: rr.left + state.s(12), top: ry, right: rr.left + state.s(100), bottom: ry + row_h }, C_TEXT, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        unsafe { SelectObject(hdc, f_ui) };
        draw_text(hdc, d.kind.label(), RECT { left: rr.left + state.s(105), top: ry, right: rr.left + state.s(260), bottom: ry + row_h }, C_ACCENT, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        unsafe { SelectObject(hdc, f_mono) };
        let cap = format!("{} free / {}", format_bytes(d.free_bytes), format_bytes(d.total_bytes));
        draw_text(hdc, &cap, RECT { left: rr.left + state.s(265), top: ry, right: rr.right - state.s(190), bottom: ry + row_h }, C_MUTED, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        draw_text(hdc, &d.status, RECT { left: rr.right - state.s(185), top: ry, right: rr.right - state.s(12), bottom: ry + row_h }, C_GREEN, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
        state.row_rects.push((rr, i));
    }
}

fn paint_about(state: &mut AppState, hdc: HDC, b: RECT, f_ui: HFONT, f_bold: HFONT, f_title: HFONT) {
    let card = RECT { left: b.left, top: b.top, right: b.right, bottom: b.top + state.s(285) };
    fill_rect(hdc, card, C_SURFACE);
    stroke_rect(hdc, card, C_BORDER);

    unsafe { SelectObject(hdc, f_title) };
    draw_text(hdc, "YuukaaCleaner v0.2.5 (x64 Native Win32 Rust)", RECT { left: card.left + state.s(18), top: card.top + state.s(18), right: card.right - state.s(18), bottom: card.top + state.s(44) }, C_TEXT, DT_LEFT | DT_SINGLELINE);

    unsafe { SelectObject(hdc, f_bold) };
    draw_text(hdc, "Created by Azis Maulana (Yuukaa Developer)", RECT { left: card.left + state.s(18), top: card.top + state.s(48), right: card.right - state.s(18), bottom: card.top + state.s(70) }, C_ACCENT, DT_LEFT | DT_SINGLELINE);

    unsafe { SelectObject(hdc, f_ui) };
    draw_text(
        hdc,
        "Built with pure Rust + Win32 API (no Electron, no WebView, no telemetry).\n\n- Analyze & Clean: temp, browser cache, NVIDIA & Windows Update old installers + disk analyzer\n- Optimize & Defrag: smart TRIM for SSD/NVMe, Defrag for HDD, DNS flush & DISM WinSxS cleanup\n- App Sleeper: Windows Eco Mode & protected process suspend/resume\n- Game Boost + HUD: High Performance power plan, Alt+Tab wake, top-right FPS/CPU/RAM/GPU HUD & RTSS support\n- VRAM Focus: Universal NVIDIA/AMD/Intel VRAM monitor, GPU priority focus, auto game switch & Alt+Tab browser wake",
        RECT { left: card.left + state.s(18), top: card.top + state.s(78), right: card.right - state.s(18), bottom: card.top + state.s(228) },
        C_MUTED,
        DT_LEFT | DT_WORDBREAK,
    );

    draw_button(state, hdc, RECT { left: card.left + state.s(18), top: card.top + state.s(236), right: card.left + state.s(215), bottom: card.top + state.s(268) }, "Restore All & Wake Apps", ActionId::RestoreDefaults, false, f_bold);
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
    for (i, c) in "YuukaaCleaner — Azis Maulana".encode_utf16().take(127).enumerate() {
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
        AppendMenuW(menu, MF_STRING, IDM_OPEN, wide("Open YuukaaCleaner").as_ptr());
        AppendMenuW(menu, MF_STRING, IDM_TRIM, wide("Quick Trim RAM").as_ptr());
        let boost_lbl = if state.boost.active { "Disable Game Boost" } else { "Enable Game Boost" };
        AppendMenuW(menu, MF_STRING, IDM_BOOST, wide(boost_lbl).as_ptr());
        let hud_lbl = if state.hud.active { "Hide Game HUD Overlay" } else { "Show Game HUD Overlay" };
        AppendMenuW(menu, MF_STRING, IDM_HUD, wide(hud_lbl).as_ptr());
        let vram_lbl = if state.vram_focus.active { "Disable VRAM Focus" } else { "Enable VRAM Focus" };
        AppendMenuW(menu, MF_STRING, IDM_VRAM, wide(vram_lbl).as_ptr());
        AppendMenuW(menu, MF_STRING, IDM_WAKE, wide("Wake All Sleeping Apps").as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, IDM_EXIT, wide("Exit YuukaaCleaner").as_ptr());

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
        WM_TIMER if wp == TIMER_RAM => {
            if state.tab == Tab::VramFocus || state.vram_focus.active {
                state.refresh_vram_async();
            }
            if unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 } {
                state.ram = booster::ram_status();
                unsafe { InvalidateRect(hwnd, null(), 0) };
            }
            0
        }
        WM_TIMER if wp == TIMER_ANIM => {
            if state.busy && unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 } {
                state.anim_tick = state.anim_tick.wrapping_add(1);
                unsafe { InvalidateRect(hwnd, null(), 0) };
            }
            0
        }
        WM_TIMER if wp == TIMER_BOOST => {
            let mut redraw = false;
            if !state.busy && state.boost.active && booster::sync_boost_foreground(&mut state.boost, &mut state.tracked_sleep) {
                if state.tab == Tab::Sleeper {
                    state.procs = sleeper::list_processes(&state.tracked_sleep);
                }
                redraw = true;
            }
            if !state.busy && state.vram_focus.active && vram::sync_vram_focus(&mut state.vram_focus, &mut state.tracked_sleep, &state.vram_cached_by_pid, vram::now_ms()) {
                state.status = state.vram_focus.status_note.clone();
                redraw = true;
            }
            if redraw && unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 } {
                unsafe { InvalidateRect(hwnd, null(), 0) };
            }
            0
        }
        WM_WORKER_DONE => {
            state.poll_worker();
            unsafe { InvalidateRect(hwnd, null(), 0) };
            0
        }
        WM_MOUSEMOVE => {
            let x = (lp & 0xFFFF) as i16 as i32;
            let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
            let hit = state.hits.iter().find(|h| x >= h.rect.left && x < h.rect.right && y >= h.rect.top && y < h.rect.bottom).map(|h| h.action);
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
            if let Some(act) = state.hits.iter().find(|h| x >= h.rect.left && x < h.rect.right && y >= h.rect.top && y < h.rect.bottom).map(|h| h.action) {
                state.trigger(act);
                return 0;
            }
            if let Some(&(_, idx)) = state.row_rects.iter().find(|(r, _)| x >= r.left && x < r.right && y >= r.top && y < r.bottom) {
                match state.tab {
                    Tab::Cleaner if state.cleaner_view == CleanerView::Categories => {
                        if let Some(c) = state.categories.get_mut(idx) {
                            c.checked = !c.checked;
                        }
                    }
                    Tab::Cleaner if state.cleaner_view == CleanerView::FolderScan => {
                        if let Some(item) = state.smart_items.get_mut(idx) {
                            item.checked = !item.checked;
                        }
                    }
                    Tab::Optimize => {
                        state.selected_drive_idx = Some(idx);
                    }
                    Tab::Sleeper => {
                        state.selected_proc_idx = Some(idx);
                    }
                    Tab::Booster => {
                        if let Some(p) = state.procs.get(idx)
                            && !p.protected
                        {
                            state.selected_game_pid = Some(p.pid);
                        }
                    }
                    Tab::VramFocus => {
                        if let Some(p) = state.vram_snap.procs.get(idx)
                            && p.role != vram::ProcGpuRole::Protected
                        {
                            let already = state.vram_focus.pinned_game.as_ref().is_some_and(|(id, _)| *id == p.pid);
                            if already {
                                state.vram_focus.pinned_game = None;
                                state.status = "Cleared pinned game — Auto-Follow active game enabled.".into();
                            } else {
                                state.vram_focus.pinned_game = Some((p.pid, p.name.clone()));
                                state.status = format!("Pinned VRAM target: {} (PID {}).", p.name, p.pid);
                            }
                        }
                    }
                    _ => {}
                }
                unsafe { InvalidateRect(hwnd, null(), 0) };
            }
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
        WM_DPICHANGED => {
            state.dpi = (wp & 0xFFFF) as u32;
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
                state.ram = booster::ram_status();
                unsafe {
                    ShowWindow(hwnd, SW_RESTORE);
                    SetForegroundWindow(hwnd);
                    InvalidateRect(hwnd, null(), 0);
                }
            } else if ev == WM_RBUTTONUP {
                show_tray_menu(state, hwnd);
            }
            0
        }
        WM_COMMAND => {
            match wp & 0xFFFF {
                IDM_OPEN => {
                    state.ram = booster::ram_status();
                    unsafe {
                        ShowWindow(hwnd, SW_RESTORE);
                        SetForegroundWindow(hwnd);
                        InvalidateRect(hwnd, null(), 0);
                    }
                }
                IDM_TRIM => state.trigger(ActionId::TrimRam),
                IDM_BOOST => state.trigger(ActionId::ToggleBoost),
                IDM_HUD => state.trigger(ActionId::ToggleHud),
                IDM_VRAM => state.trigger(ActionId::ToggleVramFocus),
                IDM_WAKE => state.trigger(ActionId::WakeAll),
                IDM_EXIT => unsafe {
                    DestroyWindow(hwnd);
                },
                _ => {}
            }
            0
        }
        WM_DESTROY => {
            state.hud.stop();
            vram::disable_vram_focus(&mut state.vram_focus, &mut state.tracked_sleep);
            remove_tray_icon(hwnd);
            booster::disable_boost(&mut state.boost, &mut state.tracked_sleep);
            sleeper::wake_all(&mut state.tracked_sleep);
            unsafe {
                KillTimer(hwnd, TIMER_RAM);
                KillTimer(hwnd, TIMER_ANIM);
                KillTimer(hwnd, TIMER_BOOST);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
                PostQuitMessage(0);
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn main() {
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let hinst: HINSTANCE = unsafe { GetModuleHandleW(null()) };
    let cls = wide("YuukaaCleanerWnd");
    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinst,
        hCursor: unsafe { LoadCursorW(null_mut(), IDC_ARROW) },
        lpszClassName: cls.as_ptr(),
        ..unsafe { std::mem::zeroed() }
    };
    unsafe { RegisterClassW(&wc) };

    let title = wide("YuukaaCleaner — Created by Azis Maulana (Yuukaa Developer)");
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            cls.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            920,
            600,
            null_mut(),
            null_mut(),
            hinst,
            null(),
        )
    };
    if hwnd.is_null() {
        return;
    }

    let dark: i32 = 1;
    unsafe { DwmSetWindowAttribute(hwnd, 20, (&dark as *const i32).cast(), 4) };

    let mut state = Box::new(AppState::new(hwnd));
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi > 0 {
        state.dpi = dpi;
    }
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);
        add_tray_icon(hwnd);
        SetTimer(hwnd, TIMER_RAM, 2000, None);
        SetTimer(hwnd, TIMER_ANIM, 120, None);
        SetTimer(hwnd, TIMER_BOOST, 500, None);
    }

    let mut msg: MSG = unsafe { std::mem::zeroed() };
    while unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
