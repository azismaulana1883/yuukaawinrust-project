#![cfg_attr(not(test), windows_subsystem = "windows")]
//! YuukaaDiskHealth — Native Win32 NVMe / SATA SSD / HDD SMART Health Monitor.
//! Created by Azis Maulana (Yuukaa Developer).

mod smart;

use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::{Dwm::DwmSetWindowAttribute, Gdi::*},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext},
        Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent},
        Shell::ShellExecuteW,
        WindowsAndMessaging::*,
    },
};

use smart::{DiskHealth, format_capacity};

const WM_MOUSELEAVE: u32 = 0x02A3;

const C_BG: COLORREF = 0x00181311;
const C_SURFACE: COLORREF = 0x00221B18;
const C_ROW_ALT: COLORREF = 0x001D1714;
const C_SEL: COLORREF = 0x003D2B1F;
const C_HOVER: COLORREF = 0x002B231E;
const C_BORDER: COLORREF = 0x003A2F2A;
const C_TEXT: COLORREF = 0x00EFE9E6;
const C_MUTED: COLORREF = 0x00A7938B;
const C_ACCENT: COLORREF = 0x00F6823B;
const C_GREEN: COLORREF = 0x005EC522;
const C_AMBER: COLORREF = 0x000B9EF5;
const C_RED: COLORREF = 0x004444EF;

#[derive(Clone, Copy, PartialEq, Eq)]
enum BtnId {
    Refresh,
    Elevate,
}

struct HitBox {
    rect: RECT,
    id: BtnId,
}

struct AppState {
    hwnd: HWND,
    dpi: u32,
    drives: Vec<DiskHealth>,
    selected: usize,
    hits: Vec<HitBox>,
    row_rects: Vec<(RECT, usize)>,
    hover: Option<BtnId>,
}

impl AppState {
    fn new(hwnd: HWND) -> Self {
        Self {
            hwnd,
            dpi: 96,
            drives: smart::scan_all_drives(),
            selected: 0,
            hits: vec![],
            row_rects: vec![],
            hover: None,
        }
    }

    fn s(&self, px: i32) -> i32 {
        (px * self.dpi as i32) / 96
    }

    fn trigger(&mut self, id: BtnId) {
        match id {
            BtnId::Refresh => {
                self.drives = smart::scan_all_drives();
                if self.selected >= self.drives.len() {
                    self.selected = 0;
                }
                unsafe { InvalidateRect(self.hwnd, null(), 0) };
            }
            BtnId::Elevate => {
                if let Ok(exe) = std::env::current_exe() {
                    let verb = wide("runas");
                    let path = wide(&exe.to_string_lossy());
                    let r = unsafe { ShellExecuteW(self.hwnd, verb.as_ptr(), path.as_ptr(), null(), null(), SW_SHOWNORMAL) };
                    if r as isize > 32 {
                        unsafe { PostQuitMessage(0) };
                    }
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

fn draw_btn(state: &mut AppState, hdc: HDC, r: RECT, label: &str, id: BtnId, primary: bool, font: HFONT) {
    let bg = if primary {
        if state.hover == Some(id) { 0x00FF964F } else { C_ACCENT }
    } else if state.hover == Some(id) {
        C_HOVER
    } else {
        C_SURFACE
    };
    fill_rect(hdc, r, bg);
    stroke_rect(hdc, r, if primary { C_ACCENT } else { C_BORDER });
    unsafe { SelectObject(hdc, font) };
    draw_text(hdc, label, r, C_TEXT, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    state.hits.push(HitBox { rect: r, id });
}

fn paint(state: &mut AppState, hdc: HDC, rc: RECT) {
    state.hits.clear();
    state.row_rects.clear();
    let w = rc.right - rc.left;
    let h = rc.bottom - rc.top;
    let top_h = state.s(48);
    let bot_h = state.s(28);
    let f_ui = make_font(-state.s(13), false, false);
    let f_bold = make_font(-state.s(14), true, false);
    let f_mono = make_font(-state.s(13), false, true);

    unsafe { SetBkMode(hdc, TRANSPARENT as i32) };
    fill_rect(hdc, rc, C_BG);

    fill_rect(hdc, RECT { left: 0, top: 0, right: w, bottom: top_h }, C_SURFACE);
    stroke_rect(hdc, RECT { left: 0, top: top_h - 1, right: w, bottom: top_h }, C_BORDER);
    unsafe { SelectObject(hdc, f_bold) };
    draw_text(hdc, &format!("YuukaaDiskHealth — {} Physical Drives Detected", state.drives.len()), RECT { left: state.s(14), top: 0, right: w - state.s(290), bottom: top_h }, C_TEXT, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

    let y = state.s(9);
    let bh = state.s(30);
    if state.drives.iter().any(|d| d.admin_needed) {
        draw_btn(state, hdc, RECT { left: w - state.s(295), top: y, right: w - state.s(105), bottom: y + bh }, "Run as Admin (Full SMART)", BtnId::Elevate, true, f_bold);
    }
    draw_btn(state, hdc, RECT { left: w - state.s(96), top: y, right: w - state.s(12), bottom: y + bh }, "Refresh", BtnId::Refresh, false, f_ui);

    // Top half: Drive list
    let list_rc = RECT { left: state.s(12), top: top_h + state.s(12), right: w - state.s(12), bottom: top_h + state.s(210) };
    fill_rect(hdc, list_rc, C_SURFACE);
    stroke_rect(hdc, list_rc, C_BORDER);

    let row_h = state.s(34);
    for (i, d) in state.drives.iter().enumerate() {
        let ry = list_rc.top + 4 + i as i32 * row_h;
        if ry + row_h > list_rc.bottom {
            break;
        }
        let rr = RECT { left: list_rc.left + 1, top: ry, right: list_rc.right - 1, bottom: ry + row_h };
        if state.selected == i {
            fill_rect(hdc, rr, C_SEL);
        } else if i % 2 == 1 {
            fill_rect(hdc, rr, C_ROW_ALT);
        }
        unsafe { SelectObject(hdc, f_bold) };
        draw_text(hdc, &format!("Disk {} — {}", d.index, d.model), RECT { left: rr.left + state.s(12), top: ry, right: rr.right - state.s(350), bottom: ry + row_h }, C_TEXT, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        unsafe { SelectObject(hdc, f_ui) };
        draw_text(hdc, &d.kind, RECT { left: rr.right - state.s(340), top: ry, right: rr.right - state.s(235), bottom: ry + row_h }, C_ACCENT, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        unsafe { SelectObject(hdc, f_mono) };
        draw_text(hdc, &format_capacity(d.capacity_bytes), RECT { left: rr.right - state.s(230), top: ry, right: rr.right - state.s(145), bottom: ry + row_h }, C_MUTED, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
        let hp_txt = d.health_pct.map(|p| format!("{p}%")).unwrap_or_else(|| "-".into());
        let hp_col = match d.health_pct {
            Some(p) if p >= 80 => C_GREEN,
            Some(p) if p >= 40 => C_AMBER,
            Some(_) => C_RED,
            None => C_MUTED,
        };
        draw_text(hdc, &hp_txt, RECT { left: rr.right - state.s(140), top: ry, right: rr.right - state.s(80), bottom: ry + row_h }, hp_col, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
        let t_txt = d.temp_c.map(|t| format!("{t} C")).unwrap_or_else(|| "-".into());
        draw_text(hdc, &t_txt, RECT { left: rr.right - state.s(75), top: ry, right: rr.right - state.s(12), bottom: ry + row_h }, C_TEXT, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
        state.row_rects.push((rr, i));
    }

    // Bottom half: Selected Drive Details
    let det_rc = RECT { left: state.s(12), top: list_rc.bottom + state.s(12), right: w - state.s(12), bottom: h - bot_h - state.s(12) };
    fill_rect(hdc, det_rc, C_SURFACE);
    stroke_rect(hdc, det_rc, C_BORDER);

    if let Some(d) = state.drives.get(state.selected) {
        unsafe { SelectObject(hdc, f_bold) };
        draw_text(hdc, &format!("{} ({}) — {}", d.model, d.kind, d.status), RECT { left: det_rc.left + state.s(14), top: det_rc.top + state.s(12), right: det_rc.right - state.s(14), bottom: det_rc.top + state.s(36) }, C_TEXT, DT_LEFT | DT_SINGLELINE);

        let rows = [
            ("Interface / Bus", d.bus_type.clone()),
            ("Capacity", format_capacity(d.capacity_bytes)),
            ("Serial Number", if d.serial.is_empty() { "-".into() } else { d.serial.clone() }),
            ("Firmware", if d.firmware.is_empty() { "-".into() } else { d.firmware.clone() }),
            ("Health Remaining", d.health_pct.map(|p| format!("{p}%")).unwrap_or_else(|| "Requires Admin / Unsupported".into())),
            ("Temperature", d.temp_c.map(|t| format!("{t} °C")).unwrap_or_else(|| "-".into())),
            ("Power-On Hours", d.power_on_hours.map(|p| format!("{p} hrs")).unwrap_or_else(|| "-".into())),
            ("Host Data Written", d.data_written_gb.map(|g| format!("{g} GB")).unwrap_or_else(|| "-".into())),
            ("Media Errors / Reallocated", format!("{} / {}", d.media_errors.map(|x| x.to_string()).unwrap_or("-".into()), d.reallocated_sectors.map(|x| x.to_string()).unwrap_or("-".into()))),
        ];
        for (idx, (k, v)) in rows.iter().enumerate() {
            let ry = det_rc.top + state.s(44 + idx as i32 * 24);
            if ry + state.s(22) > det_rc.bottom {
                break;
            }
            unsafe { SelectObject(hdc, f_ui) };
            draw_text(hdc, k, RECT { left: det_rc.left + state.s(14), top: ry, right: det_rc.left + state.s(230), bottom: ry + state.s(22) }, C_MUTED, DT_LEFT | DT_SINGLELINE);
            unsafe { SelectObject(hdc, f_mono) };
            draw_text(hdc, v, RECT { left: det_rc.left + state.s(236), top: ry, right: det_rc.right - state.s(14), bottom: ry + state.s(22) }, C_TEXT, DT_LEFT | DT_SINGLELINE);
        }
    }

    fill_rect(hdc, RECT { left: 0, top: h - bot_h, right: w, bottom: h }, C_SURFACE);
    stroke_rect(hdc, RECT { left: 0, top: h - bot_h, right: w, bottom: h - bot_h + 1 }, C_BORDER);
    unsafe { SelectObject(hdc, f_ui) };
    draw_text(hdc, "Created by Azis Maulana (Yuukaa Developer) — Supports NVMe, SATA SSD, and SATA HDD", RECT { left: state.s(12), top: h - bot_h, right: w - state.s(12), bottom: h }, C_MUTED, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

    unsafe {
        DeleteObject(f_ui);
        DeleteObject(f_bold);
        DeleteObject(f_mono);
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
        WM_MOUSEMOVE => {
            let x = (lp & 0xFFFF) as i16 as i32;
            let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
            let hit = state.hits.iter().find(|h| x >= h.rect.left && x < h.rect.right && y >= h.rect.top && y < h.rect.bottom).map(|h| h.id);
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
        WM_LBUTTONDOWN => {
            let x = (lp & 0xFFFF) as i16 as i32;
            let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
            if let Some(id) = state.hits.iter().find(|h| x >= h.rect.left && x < h.rect.right && y >= h.rect.top && y < h.rect.bottom).map(|h| h.id) {
                state.trigger(id);
                return 0;
            }
            if let Some(&(_, idx)) = state.row_rects.iter().find(|(r, _)| x >= r.left && x < r.right && y >= r.top && y < r.bottom) {
                state.selected = idx;
                unsafe { InvalidateRect(hwnd, null(), 0) };
            }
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
            let mem = unsafe { CreateCompatibleDC(hdc) };
            let bmp = unsafe { CreateCompatibleBitmap(hdc, w, h) };
            let old = unsafe { SelectObject(mem, bmp) };
            paint(state, mem, rc);
            unsafe {
                BitBlt(hdc, 0, 0, w, h, mem, 0, 0, SRCCOPY);
                SelectObject(mem, old);
                DeleteObject(bmp);
                DeleteDC(mem);
                EndPaint(hwnd, &ps);
            }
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
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let hinst: HINSTANCE = unsafe { GetModuleHandleW(null()) };
    let cls = wide("YuukaaDiskHealthWnd");
    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinst,
        hCursor: unsafe { LoadCursorW(null_mut(), IDC_ARROW) },
        lpszClassName: cls.as_ptr(),
        ..unsafe { std::mem::zeroed() }
    };
    unsafe { RegisterClassW(&wc) };

    let title = wide("YuukaaDiskHealth — Created by Azis Maulana (Yuukaa Developer)");
    let hwnd = unsafe {
        CreateWindowExW(0, cls.as_ptr(), title.as_ptr(), WS_OVERLAPPEDWINDOW | WS_VISIBLE, CW_USEDEFAULT, CW_USEDEFAULT, 840, 560, null_mut(), null_mut(), hinst, null())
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
    unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize) };

    let mut msg: MSG = unsafe { std::mem::zeroed() };
    while unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
