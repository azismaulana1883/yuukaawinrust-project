#![cfg_attr(not(test), windows_subsystem = "windows")]
//! Yuukaa USB Writer ("Rufus Versi Adem") — Thermal-safe Pure-Rust USB Bootable Flasher.
//! Created by Azis Maulana (Yuukaa Developer).

mod flasher;

use flasher::{CopyProgress, FormatMode, SpeedMode, UsbDisk};
use std::{
    mem::size_of,
    path::{Path, PathBuf},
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
        Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
        LibraryLoader::GetModuleHandleW,
    },
    UI::{
        Controls::Dialogs::{GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_PATHMUSTEXIST, OPENFILENAMEW},
        HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext},
        Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent},
        Shell::{IsUserAnAdmin, ShellExecuteW},
        WindowsAndMessaging::*,
    },
};

const WM_WORKER_MSG: u32 = WM_APP + 1;
const WM_MOUSELEAVE: u32 = 0x02A3;

const C_BG: COLORREF = 0x00171412;
const C_SURFACE: COLORREF = 0x00211D1A;
const C_CARD: COLORREF = 0x002A2521;
const C_HOVER: COLORREF = 0x0037302B;
const C_SEL: COLORREF = 0x004A3829;
const C_BORDER: COLORREF = 0x00443D37;
const C_TEXT: COLORREF = 0x00F4F4F4;
const C_MUTED: COLORREF = 0x00A6A09B;
const C_ACCENT: COLORREF = 0x00E87C38;
const C_GREEN: COLORREF = 0x0058C973;
const C_AMBER: COLORREF = 0x0041A9F5;
const C_RED: COLORREF = 0x004444EF;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    RestartAdmin,
    BrowseIso,
    RefreshDisks,
    SelectDisk(usize),
    SetFormatMode(FormatMode),
    SetSpeedMode(SpeedMode),
    StartFlash,
    CancelFlash,
}

struct HitBox {
    rect: RECT,
    action: Action,
}

enum WorkerEvent {
    DisksLoaded(Result<Vec<UsbDisk>, String>),
    Progress(CopyProgress),
    FlashDone(Result<String, String>),
}

struct AppState {
    hwnd: HWND,
    dpi: u32,
    is_admin: bool,
    iso_path: PathBuf,
    disks: Vec<UsbDisk>,
    selected_disk: Option<usize>,
    format_mode: FormatMode,
    speed_mode: SpeedMode,
    busy: bool,
    progress: CopyProgress,
    status_line: String,
    cancel_flag: Arc<AtomicBool>,
    hit_boxes: Vec<HitBox>,
    hover: Option<Action>,
    tx: Sender<WorkerEvent>,
    rx: Receiver<WorkerEvent>,
}

impl AppState {
    fn new(hwnd: HWND) -> Self {
        let (tx, rx) = mpsc::channel();
        let is_admin = unsafe { IsUserAnAdmin() != 0 };
        let iso_path = find_default_iso().unwrap_or_else(|| PathBuf::from(r"G:\windows-rust-iso\output\Win11-Yuukaa.iso"));
        let mut st = Self {
            hwnd,
            dpi: 96,
            is_admin,
            iso_path,
            disks: Vec::new(),
            selected_disk: None,
            format_mode: FormatMode::DualFat32PlusNtfs,
            speed_mode: SpeedMode::Adem,
            busy: false,
            progress: CopyProgress {
                pct: 0,
                copied_mb: 0,
                total_mb: 0,
                current_file: String::new(),
                phase: "Ready to write Win11-Yuukaa ISO safely without overheating USB SSD.".into(),
            },
            status_line: "Created by Azis Maulana (Yuukaa Developer) — Dual FAT32 Boot + NTFS Data supported.".into(),
            cancel_flag: Arc::new(AtomicBool::new(false)),
            hit_boxes: Vec::new(),
            hover: None,
            tx,
            rx,
        };
        st.refresh_disks();
        st
    }

    fn s(&self, px: i32) -> i32 {
        (px * self.dpi as i32 + 48) / 96
    }

    fn refresh_disks(&mut self) {
        if self.busy {
            return;
        }
        self.status_line = "Scanning external USB flash drives & USB SSD enclosures...".into();
        let tx = self.tx.clone();
        let hw = self.hwnd as isize;
        thread::spawn(move || {
            let res = flasher::scan_usb_disks();
            let _ = tx.send(WorkerEvent::DisksLoaded(res));
            unsafe { PostMessageW(hw as HWND, WM_WORKER_MSG, 0, 0) };
        });
    }

    fn poll_worker(&mut self) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                WorkerEvent::DisksLoaded(Ok(list)) => {
                    self.disks = list;
                    self.selected_disk = if self.disks.is_empty() { None } else { Some(0) };
                    self.status_line = if self.disks.is_empty() {
                        "No external USB disk detected — plug in your USB/SSD enclosure and click Refresh.".into()
                    } else {
                        format!("Found {} USB drive(s). Internal system NVMe/SATA drives are hidden for safety.", self.disks.len())
                    };
                }
                WorkerEvent::DisksLoaded(Err(e)) => {
                    self.status_line = format!("Disk scan note: {e}");
                }
                WorkerEvent::Progress(p) => {
                    self.progress = p;
                }
                WorkerEvent::FlashDone(res) => {
                    self.busy = false;
                    match res {
                        Ok(msg) => {
                            self.status_line = msg;
                            self.refresh_disks();
                        }
                        Err(e) => {
                            self.status_line = format!("Error: {e}");
                        }
                    }
                }
            }
        }
    }

    fn trigger(&mut self, act: Action) {
        match act {
            Action::RestartAdmin => {
                if relaunch_as_admin(self.hwnd) {
                    unsafe { PostQuitMessage(0) };
                } else {
                    self.status_line = "UAC elevation cancelled by user.".into();
                }
            }
            Action::BrowseIso if !self.busy => {
                if let Some(p) = pick_iso_dialog(self.hwnd) {
                    self.iso_path = p;
                    self.status_line = format!("Selected ISO: {}", self.iso_path.display());
                }
            }
            Action::RefreshDisks if !self.busy => {
                self.refresh_disks();
            }
            Action::SelectDisk(idx) if !self.busy => {
                if idx < self.disks.len() {
                    self.selected_disk = Some(idx);
                    let d = &self.disks[idx];
                    self.status_line = format!(
                        "Target: Disk {} — {} ({})",
                        d.number,
                        d.model,
                        flasher::format_size_gb(d.size_bytes)
                    );
                }
            }
            Action::SetFormatMode(m) if !self.busy => {
                self.format_mode = m;
            }
            Action::SetSpeedMode(s) if !self.busy => {
                self.speed_mode = s;
            }
            Action::CancelFlash if self.busy => {
                self.cancel_flag.store(true, Ordering::SeqCst);
                self.status_line = "Cancelling safely after current 4 MB chunk...".into();
            }
            Action::StartFlash if !self.busy => {
                if !self.is_admin {
                    self.status_line = "Disk formatting/mounting needs Administrator — click 'Run as Admin' above.".into();
                    return;
                }
                let Some(disk) = self.selected_disk.and_then(|i| self.disks.get(i).cloned()) else {
                    self.status_line = "Select a USB disk first.".into();
                    return;
                };
                if !self.iso_path.is_file() {
                    self.status_line = format!("ISO file missing: {}", self.iso_path.display());
                    return;
                }
                if self.format_mode != FormatMode::CopyVerifyOnly {
                    let msg = wide(&format!(
                        "PERINGATAN FORMAT DISK USB!\n\n\
                        Target: Disk {} — {} ({})\n\
                        Mode: {}\n\n\
                        Semua data di USB/SSD Enclosure ini akan DIHAPUS sebelum menulis {}.\n\
                        Drive internal Windows C:\\ dan data D/E/F/G tidak tersentuh.\n\n\
                        Lanjutkan?",
                        disk.number,
                        disk.model,
                        flasher::format_size_gb(disk.size_bytes),
                        match self.format_mode {
                            FormatMode::DualFat32PlusNtfs => "Dual Partition: 32 GB FAT32 Boot + NTFS Data/Games",
                            FormatMode::SingleFat32 => "Single FAT32 <= 32 GB Bootable",
                            FormatMode::CopyVerifyOnly => "Copy & Verify Only",
                        },
                        self.iso_path.file_name().unwrap_or_default().to_string_lossy()
                    ));
                    let cap = wide("Yuukaa USB Writer — Konfirmasi");
                    let ans = unsafe { MessageBoxW(self.hwnd, msg.as_ptr(), cap.as_ptr(), MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) };
                    if ans != IDYES {
                        self.status_line = "Operation cancelled by user.".into();
                        return;
                    }
                }
                self.busy = true;
                self.cancel_flag.store(false, Ordering::SeqCst);
                self.progress = CopyProgress {
                    pct: 0,
                    copied_mb: 0,
                    total_mb: 0,
                    current_file: String::new(),
                    phase: "Starting cool USB write...".into(),
                };
                self.status_line = "Writing bootable USB in throttled chunks — please do not unplug...".into();
                let iso = self.iso_path.clone();
                let mode = self.format_mode;
                let speed = self.speed_mode;
                let cancel = self.cancel_flag.clone();
                let tx = self.tx.clone();
                let hw = self.hwnd as isize;
                thread::spawn(move || {
                    let tx_prog = tx.clone();
                    let res = flasher::write_iso_to_usb(&iso, &disk, mode, speed, cancel, move |p| {
                        let _ = tx_prog.send(WorkerEvent::Progress(p));
                        unsafe { PostMessageW(hw as HWND, WM_WORKER_MSG, 0, 0) };
                    });
                    let _ = tx.send(WorkerEvent::FlashDone(res));
                    unsafe { PostMessageW(hw as HWND, WM_WORKER_MSG, 0, 0) };
                });
            }
            _ => {}
        }
        unsafe { InvalidateRect(self.hwnd, null(), 0) };
    }
}

fn find_default_iso() -> Option<PathBuf> {
    let candidates = [
        Path::new(r"G:\windows-rust-iso\output\Win11-Yuukaa.iso").to_path_buf(),
        Path::new(r"output\Win11-Yuukaa.iso").to_path_buf(),
    ];
    for c in &candidates {
        if c.is_file() {
            return Some(c.clone());
        }
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let beside = dir.join("output").join("Win11-Yuukaa.iso");
        if beside.is_file() {
            return Some(beside);
        }
    }
    None
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn relaunch_as_admin(hwnd: HWND) -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let verb = wide("runas");
    let file = wide(&exe.to_string_lossy());
    let rc = unsafe { ShellExecuteW(hwnd, verb.as_ptr(), file.as_ptr(), null(), null(), SW_SHOWNORMAL) as isize };
    rc > 32
}

fn pick_iso_dialog(hwnd: HWND) -> Option<PathBuf> {
    let mut buf = [0u16; 1024];
    let filter = wide("Windows ISO Image (*.iso)\0*.iso\0All Files (*.*)\0*.*\0");
    let title = wide("Select Win11-Yuukaa ISO Image");
    let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    ofn.lStructSize = size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = hwnd;
    ofn.lpstrFilter = filter.as_ptr();
    ofn.lpstrFile = buf.as_mut_ptr();
    ofn.nMaxFile = buf.len() as u32;
    ofn.lpstrTitle = title.as_ptr();
    ofn.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST;
    let ok = unsafe { GetOpenFileNameW(&mut ofn) };
    if ok != 0 {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let s = String::from_utf16_lossy(&buf[..len]);
        if !s.is_empty() {
            return Some(PathBuf::from(s));
        }
    }
    None
}

fn make_font(hdc: HDC, pt: i32, bold: bool) -> HFONT {
    let log_pix = unsafe { GetDeviceCaps(hdc, LOGPIXELSY as i32) }.max(96);
    let height = -((pt * log_pix) / 72);
    let weight = if bold { FW_SEMIBOLD as i32 } else { FW_NORMAL as i32 };
    let face = wide("Segoe UI");
    unsafe {
        CreateFontW(
            height, 0, 0, 0, weight, 0, 0, 0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            (DEFAULT_PITCH | FF_DONTCARE) as u32,
            face.as_ptr(),
        )
    }
}

fn fill_rect(hdc: HDC, r: RECT, col: COLORREF) {
    unsafe {
        let br = CreateSolidBrush(col);
        FillRect(hdc, &r, br);
        DeleteObject(br);
    }
}

fn frame_rect(hdc: HDC, r: RECT, col: COLORREF) {
    unsafe {
        let br = CreateSolidBrush(col);
        FrameRect(hdc, &r, br);
        DeleteObject(br);
    }
}

fn draw_text(hdc: HDC, text: &str, r: RECT, col: COLORREF, flags: u32) {
    let mut w = wide(text);
    let mut rc = r;
    unsafe {
        SetTextColor(hdc, col);
        SetBkMode(hdc, TRANSPARENT as i32);
        DrawTextW(hdc, w.as_mut_ptr(), (w.len() - 1) as i32, &mut rc, flags);
    }
}

fn draw_button(state: &mut AppState, hdc: HDC, rect: RECT, label: &str, action: Action, primary: bool, selected: bool, disabled: bool) {
    let hovered = !disabled && state.hover == Some(action);
    let bg = if disabled {
        C_SURFACE
    } else if primary {
        if hovered { 0x00FF964F } else { C_ACCENT }
    } else if selected {
        C_SEL
    } else if hovered {
        C_HOVER
    } else {
        C_CARD
    };
    let brd = if primary || selected { C_ACCENT } else { C_BORDER };
    let fg = if disabled { C_MUTED } else { C_TEXT };
    fill_rect(hdc, rect, bg);
    frame_rect(hdc, rect, brd);
    draw_text(hdc, label, rect, fg, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    if !disabled {
        state.hit_boxes.push(HitBox { rect, action });
    }
}

fn paint_window(state: &mut AppState, hdc: HDC, client: RECT) {
    state.hit_boxes.clear();
    let w = (client.right - client.left).max(1);
    let h = (client.bottom - client.top).max(1);
    let mem_dc = unsafe { CreateCompatibleDC(hdc) };
    let mem_bmp = unsafe { CreateCompatibleBitmap(hdc, w, h) };
    let old_bmp = unsafe { SelectObject(mem_dc, mem_bmp) };

    let f_title = make_font(mem_dc, 12, true);
    let f_bold = make_font(mem_dc, 9, true);
    let f_body = make_font(mem_dc, 9, false);
    let f_small = make_font(mem_dc, 8, false);
    let old_font = unsafe { SelectObject(mem_dc, f_body) };

    fill_rect(mem_dc, client, C_BG);
    let pad = state.s(18);
    let r_edge = w - pad;

    // Header
    fill_rect(mem_dc, RECT { left: 0, top: 0, right: w, bottom: state.s(54) }, C_SURFACE);
    fill_rect(mem_dc, RECT { left: 0, top: state.s(53), right: w, bottom: state.s(54) }, C_BORDER);
    unsafe { SelectObject(mem_dc, f_title) };
    draw_text(
        mem_dc,
        "Yuukaa USB Writer — Bootable Flasher \"Adem\" Mode",
        RECT { left: pad, top: state.s(6), right: r_edge - state.s(220), bottom: state.s(30) },
        C_TEXT,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
    );
    unsafe { SelectObject(mem_dc, f_small) };
    let adm_lbl = if state.is_admin { "ADMINISTRATOR READY" } else { "STANDARD USER (UAC needed to format)" };
    draw_text(
        mem_dc,
        adm_lbl,
        RECT { left: pad, top: state.s(30), right: r_edge - state.s(220), bottom: state.s(48) },
        if state.is_admin { C_GREEN } else { C_AMBER },
        DT_LEFT | DT_SINGLELINE,
    );
    unsafe { SelectObject(mem_dc, f_bold) };
    if !state.is_admin {
        draw_button(
            state,
            mem_dc,
            RECT { left: r_edge - state.s(210), top: state.s(12), right: r_edge - state.s(92), bottom: state.s(40) },
            "Run as Admin",
            Action::RestartAdmin,
            true,
            false,
            false,
        );
    }
    draw_button(
        state,
        mem_dc,
        RECT { left: r_edge - state.s(86), top: state.s(12), right: r_edge, bottom: state.s(40) },
        "Refresh USB",
        Action::RefreshDisks,
        false,
        false,
        state.busy,
    );

    // 1. Source ISO card
    let mut y = state.s(68);
    let iso_card = RECT { left: pad, top: y, right: r_edge, bottom: y + state.s(54) };
    fill_rect(mem_dc, iso_card, C_CARD);
    frame_rect(mem_dc, iso_card, C_BORDER);
    let browse_rc = RECT { left: iso_card.right - state.s(124), top: iso_card.top + state.s(11), right: iso_card.right - state.s(12), bottom: iso_card.bottom - state.s(11) };
    unsafe { SelectObject(mem_dc, f_bold) };
    draw_text(
        mem_dc,
        "1. Source Windows 11 Yuukaa ISO:",
        RECT { left: iso_card.left + state.s(12), top: iso_card.top + state.s(6), right: browse_rc.left - state.s(8), bottom: iso_card.top + state.s(25) },
        C_TEXT,
        DT_LEFT | DT_SINGLELINE,
    );
    unsafe { SelectObject(mem_dc, f_small) };
    let iso_size = std::fs::metadata(&state.iso_path).map(|m| format!("{:.2} GiB", m.len() as f64 / (1024.0 * 1024.0 * 1024.0))).unwrap_or_else(|_| "Not found".into());
    draw_text(
        mem_dc,
        &format!("{}  [{}]", state.iso_path.display(), iso_size),
        RECT { left: iso_card.left + state.s(12), top: iso_card.top + state.s(27), right: browse_rc.left - state.s(8), bottom: iso_card.bottom - state.s(6) },
        if state.iso_path.is_file() { C_GREEN } else { C_RED },
        DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
    );
    unsafe { SelectObject(mem_dc, f_body) };
    draw_button(state, mem_dc, browse_rc, "Browse .ISO", Action::BrowseIso, false, false, state.busy);
    y = iso_card.bottom + state.s(12);

    // 2. USB Disk selector
    unsafe { SelectObject(mem_dc, f_bold) };
    draw_text(
        mem_dc,
        "2. Target USB Drive / External SSD Enclosure (Internal Disks Hidden):",
        RECT { left: pad, top: y, right: r_edge, bottom: y + state.s(20) },
        C_TEXT,
        DT_LEFT | DT_SINGLELINE,
    );
    y += state.s(24);
    let disk_area_h = state.s(108);
    if state.disks.is_empty() {
        let rc = RECT { left: pad, top: y, right: r_edge, bottom: y + disk_area_h };
        fill_rect(mem_dc, rc, C_CARD);
        frame_rect(mem_dc, rc, C_BORDER);
        unsafe { SelectObject(mem_dc, f_body) };
        draw_text(mem_dc, "No USB flash drive or USB SSD enclosure found. Click 'Refresh USB'.", rc, C_MUTED, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    } else {
        let row_h = state.s(34);
        for (idx, d) in state.disks.iter().take(3).enumerate() {
            let ry = y + (idx as i32) * (row_h + state.s(3));
            let rc = RECT { left: pad, top: ry, right: r_edge, bottom: ry + row_h };
            let sel = state.selected_disk == Some(idx);
            let hovered = !state.busy && state.hover == Some(Action::SelectDisk(idx));
            fill_rect(mem_dc, rc, if sel { C_SEL } else if hovered { C_HOVER } else { C_CARD });
            frame_rect(mem_dc, rc, if sel { C_ACCENT } else { C_BORDER });
            unsafe { SelectObject(mem_dc, f_body) };
            let let_txt = if d.drive_letters.is_empty() { "Unmounted".into() } else { d.drive_letters.clone() };
            let txt = format!(
                "Disk {}  |  {}  |  {}  [{}]  ({})",
                d.number,
                d.model,
                flasher::format_size_gb(d.size_bytes),
                d.part_style,
                let_txt
            );
            draw_text(mem_dc, &txt, RECT { left: rc.left + state.s(12), top: rc.top, right: rc.right - state.s(12), bottom: rc.bottom }, C_TEXT, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
            if !state.busy {
                state.hit_boxes.push(HitBox { rect: rc, action: Action::SelectDisk(idx) });
            }
        }
    }
    y += disk_area_h + state.s(10);

    // 3. Partition Mode & Thermal Speed
    unsafe { SelectObject(mem_dc, f_bold) };
    draw_text(mem_dc, "3. Partition Layout (FAT32 Boot = Zero Rufus / Game Data Safe on 2nd Partition):", RECT { left: pad, top: y, right: r_edge, bottom: y + state.s(20) }, C_TEXT, DT_LEFT | DT_SINGLELINE);
    y += state.s(22);
    let col_w3 = ((r_edge - pad) - 2 * state.s(8)) / 3;
    let m_h = state.s(34);
    let modes = [
        ("Dual: 32GB FAT32 + NTFS Data", FormatMode::DualFat32PlusNtfs),
        ("Single FAT32 (<= 32GB USB)", FormatMode::SingleFat32),
        ("Copy / Verify Only (Resume)", FormatMode::CopyVerifyOnly),
    ];
    unsafe { SelectObject(mem_dc, f_small) };
    for (i, &(lbl, m)) in modes.iter().enumerate() {
        let l = pad + (i as i32) * (col_w3 + state.s(8));
        draw_button(state, mem_dc, RECT { left: l, top: y, right: l + col_w3, bottom: y + m_h }, lbl, Action::SetFormatMode(m), false, state.format_mode == m, state.busy);
    }
    y += m_h + state.s(12);

    unsafe { SelectObject(mem_dc, f_bold) };
    draw_text(mem_dc, "4. Cooling Speed Profile (Prevents SSD Enclosure Overheating):", RECT { left: pad, top: y, right: r_edge, bottom: y + state.s(20) }, C_TEXT, DT_LEFT | DT_SINGLELINE);
    y += state.s(22);
    let speeds = [
        ("Adem (~10 MB/s + Jeda)", SpeedMode::Adem),
        ("Seimbang (~25 MB/s)", SpeedMode::Seimbang),
        ("Cepat (Full Speed)", SpeedMode::Cepat),
    ];
    unsafe { SelectObject(mem_dc, f_small) };
    for (i, &(lbl, sp)) in speeds.iter().enumerate() {
        let l = pad + (i as i32) * (col_w3 + state.s(8));
        draw_button(state, mem_dc, RECT { left: l, top: y, right: l + col_w3, bottom: y + m_h }, lbl, Action::SetSpeedMode(sp), false, state.speed_mode == sp, state.busy);
    }
    y += m_h + state.s(14);

    // 5. Progress bar & action button
    let prog_rc = RECT { left: pad, top: y, right: r_edge, bottom: y + state.s(22) };
    fill_rect(mem_dc, prog_rc, C_CARD);
    frame_rect(mem_dc, prog_rc, C_BORDER);
    if state.progress.pct > 0 {
        let fw = ((prog_rc.right - prog_rc.left - 2) * (state.progress.pct.min(100) as i32)) / 100;
        fill_rect(mem_dc, RECT { left: prog_rc.left + 1, top: prog_rc.top + 1, right: prog_rc.left + 1 + fw, bottom: prog_rc.bottom - 1 }, C_GREEN);
    }
    unsafe { SelectObject(mem_dc, f_small) };
    let bar_txt = if state.progress.total_mb > 0 {
        format!("{}%  ({} / {} MB)  —  {}  {}", state.progress.pct, state.progress.copied_mb, state.progress.total_mb, state.progress.phase, state.progress.current_file)
    } else {
        state.progress.phase.clone()
    };
    draw_text(mem_dc, &bar_txt, prog_rc, C_TEXT, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    y = prog_rc.bottom + state.s(12);

    unsafe { SelectObject(mem_dc, f_bold) };
    if state.busy {
        draw_button(state, mem_dc, RECT { left: pad, top: y, right: r_edge, bottom: y + state.s(38) }, "Cancel Safe Copy", Action::CancelFlash, false, false, false);
    } else {
        draw_button(state, mem_dc, RECT { left: pad, top: y, right: r_edge, bottom: y + state.s(38) }, "START COOL FLASH + SHA-256 VERIFY", Action::StartFlash, true, false, state.disks.is_empty());
    }

    // Footer status
    let foot_h = state.s(28);
    fill_rect(mem_dc, RECT { left: 0, top: h - foot_h, right: w, bottom: h }, C_SURFACE);
    fill_rect(mem_dc, RECT { left: 0, top: h - foot_h, right: w, bottom: h - foot_h + 1 }, C_BORDER);
    unsafe { SelectObject(mem_dc, f_small) };
    let foot_col = if state.status_line.starts_with("Error:") { C_RED } else if state.status_line.starts_with("DONE") { C_GREEN } else { C_AMBER };
    draw_text(mem_dc, &state.status_line.clone(), RECT { left: pad, top: h - foot_h, right: r_edge, bottom: h }, foot_col, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);

    unsafe {
        BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
        SelectObject(mem_dc, old_font);
        DeleteObject(f_title);
        DeleteObject(f_bold);
        DeleteObject(f_body);
        DeleteObject(f_small);
        SelectObject(mem_dc, old_bmp);
        DeleteObject(mem_bmp);
        DeleteDC(mem_dc);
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
        WM_DPICHANGED => {
            let new_dpi = (wp & 0xFFFF) as u32;
            if new_dpi > 0 {
                state.dpi = new_dpi;
            }
            unsafe { InvalidateRect(hwnd, null(), 0) };
            0
        }
        WM_WORKER_MSG => {
            state.poll_worker();
            unsafe { InvalidateRect(hwnd, null(), 0) };
            0
        }
        WM_MOUSEMOVE => {
            let x = (lp & 0xFFFF) as i16 as i32;
            let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
            let hit = state.hit_boxes.iter().rev().find(|h| x >= h.rect.left && x < h.rect.right && y >= h.rect.top && y < h.rect.bottom).map(|h| h.action);
            if hit != state.hover {
                state.hover = hit;
                unsafe { InvalidateRect(hwnd, null(), 0) };
            }
            let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
            unsafe { TrackMouseEvent(&mut tme) };
            0
        }
        WM_MOUSELEAVE => {
            if state.hover.is_some() {
                state.hover = None;
                unsafe { InvalidateRect(hwnd, null(), 0) };
            }
            0
        }
        WM_LBUTTONUP => {
            let x = (lp & 0xFFFF) as i16 as i32;
            let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
            if let Some(act) = state.hit_boxes.iter().rev().find(|h| x >= h.rect.left && x < h.rect.right && y >= h.rect.top && y < h.rect.bottom).map(|h| h.action) {
                state.trigger(act);
            }
            0
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            let mut client: RECT = unsafe { std::mem::zeroed() };
            unsafe { GetClientRect(hwnd, &mut client) };
            paint_window(state, hdc, client);
            unsafe { EndPaint(hwnd, &ps) };
            0
        }
        WM_DESTROY => {
            unsafe {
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
    unsafe {
        let _ = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let hinst: HINSTANCE = unsafe { GetModuleHandleW(null()) };
    let cls = wide("YuukaaUSBWriterWnd");
    let icon = unsafe { LoadIconW(hinst, 1 as _) };
    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinst,
        hIcon: icon,
        hCursor: unsafe { LoadCursorW(null_mut(), IDC_ARROW) },
        lpszClassName: cls.as_ptr(),
        ..unsafe { std::mem::zeroed() }
    };
    unsafe { RegisterClassW(&wc) };

    let title = wide("Yuukaa USB Writer — Rufus Versi Adem (Win11-Yuukaa)");
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            cls.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            780,
            560,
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
    unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as _) };

    let mut msg: MSG = unsafe { std::mem::zeroed() };
    while unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    unsafe { CoUninitialize() };
}
