#![cfg_attr(not(test), windows_subsystem = "windows")]
//! YuukaaSnip — Lightweight Native Win32 Snipping Tool with Direct Print & PNG Save.
//! Created by Azis Maulana (Yuukaa Developer).

use std::{
    ptr::{copy_nonoverlapping, null, null_mut},
    thread,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::{Dwm::DwmSetWindowAttribute, Gdi::*},
    Storage::Xps::{DOCINFOW, EndDoc, EndPage, StartDocW, StartPage},
    System::{
        DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
        LibraryLoader::GetModuleHandleW,
        Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
    },
    UI::{
        Controls::Dialogs::{GetSaveFileNameW, OFN_OVERWRITEPROMPT, OPENFILENAMEW, PD_RETURNDC, PRINTDLGW, PrintDlgW},
        HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext},
        Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE},
        WindowsAndMessaging::*,
    },
};

const WM_MOUSELEAVE: u32 = 0x02A3;
const CF_DIB: u32 = 8;

const C_BG: COLORREF = 0x00181311;
const C_SURFACE: COLORREF = 0x00221B18;
const C_HOVER: COLORREF = 0x002B231E;
const C_BORDER: COLORREF = 0x003A2F2A;
const C_TEXT: COLORREF = 0x00EFE9E6;
const C_MUTED: COLORREF = 0x00A7938B;
const C_ACCENT: COLORREF = 0x00F6823B;

#[derive(Clone, Copy, PartialEq, Eq)]
enum BtnId {
    Region,
    Fullscreen,
    Delay3s,
    Copy,
    SavePng,
    Print,
}

struct HitBox {
    rect: RECT,
    id: BtnId,
}

/// Captured image stored as top-down 32-bit BGRA pixels.
#[derive(Clone)]
struct Capture {
    width: i32,
    height: i32,
    bgra: Vec<u8>,
}

struct AppState {
    hwnd: HWND,
    dpi: u32,
    capture: Option<Capture>,
    status: String,
    hits: Vec<HitBox>,
    hover: Option<BtnId>,
}

struct OverlayState {
    vw: i32,
    vh: i32,
    bg_bmp: HBITMAP,
    dragging: bool,
    start: POINT,
    cur: POINT,
    done_rect: Option<RECT>,
    cancelled: bool,
}

impl AppState {
    fn new(hwnd: HWND) -> Self {
        Self {
            hwnd,
            dpi: 96,
            capture: None,
            status: "Ready — Choose Region, Fullscreen, or Delay 3s. Created by Azis Maulana (Yuukaa Developer)".into(),
            hits: vec![],
            hover: None,
        }
    }

    fn s(&self, px: i32) -> i32 {
        (px * self.dpi as i32) / 96
    }

    fn handle_button(&mut self, id: BtnId) {
        match id {
            BtnId::Region => {
                unsafe { ShowWindow(self.hwnd, SW_HIDE) };
                thread::sleep(Duration::from_millis(220));
                if let Some(cap) = run_region_snip() {
                    self.status = format!("Captured region {}x{} px (copied to clipboard).", cap.width, cap.height);
                    let _ = copy_to_clipboard(&cap);
                    self.capture = Some(cap);
                } else {
                    self.status = "Region snip cancelled.".into();
                }
                unsafe {
                    ShowWindow(self.hwnd, SW_SHOW);
                    SetForegroundWindow(self.hwnd);
                }
            }
            BtnId::Fullscreen => {
                unsafe { ShowWindow(self.hwnd, SW_HIDE) };
                thread::sleep(Duration::from_millis(220));
                let cap = capture_virtual_screen();
                let _ = copy_to_clipboard(&cap);
                self.status = format!("Captured fullscreen {}x{} px (copied to clipboard).", cap.width, cap.height);
                self.capture = Some(cap);
                unsafe {
                    ShowWindow(self.hwnd, SW_SHOW);
                    SetForegroundWindow(self.hwnd);
                }
            }
            BtnId::Delay3s => {
                unsafe { ShowWindow(self.hwnd, SW_HIDE) };
                thread::sleep(Duration::from_secs(3));
                let cap = capture_virtual_screen();
                let _ = copy_to_clipboard(&cap);
                self.status = format!("Captured after 3s delay: {}x{} px (copied to clipboard).", cap.width, cap.height);
                self.capture = Some(cap);
                unsafe {
                    ShowWindow(self.hwnd, SW_SHOW);
                    SetForegroundWindow(self.hwnd);
                }
            }
            BtnId::Copy => {
                if let Some(ref cap) = self.capture {
                    self.status = if copy_to_clipboard(cap) {
                        "Copied screenshot to clipboard.".into()
                    } else {
                        "Failed to copy to clipboard.".into()
                    };
                } else {
                    self.status = "Nothing captured yet.".into();
                }
            }
            BtnId::SavePng => {
                if let Some(ref cap) = self.capture {
                    match save_png_dialog(self.hwnd, cap) {
                        Ok(Some(path)) => self.status = format!("Saved PNG: {path}"),
                        Ok(None) => self.status = "Save cancelled.".into(),
                        Err(e) => self.status = format!("Save error: {e}"),
                    }
                } else {
                    self.status = "Nothing captured yet.".into();
                }
            }
            BtnId::Print => {
                if let Some(ref cap) = self.capture {
                    match print_capture(self.hwnd, cap) {
                        Ok(true) => self.status = "Sent screenshot to printer.".into(),
                        Ok(false) => self.status = "Print cancelled.".into(),
                        Err(e) => self.status = format!("Print error: {e}"),
                    }
                } else {
                    self.status = "Nothing captured yet.".into();
                }
            }
        }
        unsafe { InvalidateRect(self.hwnd, null(), 0) };
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn capture_rect_bgra(x: i32, y: i32, w: i32, h: i32) -> Capture {
    let w = w.max(1);
    let h = h.max(1);
    unsafe {
        let screen_dc = GetDC(null_mut());
        let mem_dc = CreateCompatibleDC(screen_dc);
        let bmp = CreateCompatibleBitmap(screen_dc, w, h);
        let old = SelectObject(mem_dc, bmp);
        BitBlt(mem_dc, 0, 0, w, h, screen_dc, x, y, SRCCOPY | CAPTUREBLT);

        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..std::mem::zeroed()
            },
            bmiColors: [std::mem::zeroed()],
        };
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        GetDIBits(mem_dc, bmp, 0, h as u32, bgra.as_mut_ptr().cast(), &mut bi, DIB_RGB_COLORS);

        SelectObject(mem_dc, old);
        DeleteObject(bmp);
        DeleteDC(mem_dc);
        ReleaseDC(null_mut(), screen_dc);
        Capture { width: w, height: h, bgra }
    }
}

fn capture_virtual_screen() -> Capture {
    let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
    let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
    let vw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) }.max(1);
    let vh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) }.max(1);
    capture_rect_bgra(vx, vy, vw, vh)
}

fn run_region_snip() -> Option<Capture> {
    let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
    let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
    let vw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) }.max(1);
    let vh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) }.max(1);

    let bg_bmp = unsafe {
        let sdc = GetDC(null_mut());
        let mdc = CreateCompatibleDC(sdc);
        let bmp = CreateCompatibleBitmap(sdc, vw, vh);
        let old = SelectObject(mdc, bmp);
        BitBlt(mdc, 0, 0, vw, vh, sdc, vx, vy, SRCCOPY | CAPTUREBLT);
        SelectObject(mdc, old);
        DeleteDC(mdc);
        ReleaseDC(null_mut(), sdc);
        bmp
    };

    let hinst: HINSTANCE = unsafe { GetModuleHandleW(null()) };
    let cls = wide("YuukaaSnipOverlay");
    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(overlay_proc),
        hInstance: hinst,
        hCursor: unsafe { LoadCursorW(null_mut(), IDC_CROSS) },
        lpszClassName: cls.as_ptr(),
        ..unsafe { std::mem::zeroed() }
    };
    unsafe { RegisterClassW(&wc) };

    let mut ov = Box::new(OverlayState {
        vw,
        vh,
        bg_bmp,
        dragging: false,
        start: POINT { x: 0, y: 0 },
        cur: POINT { x: 0, y: 0 },
        done_rect: None,
        cancelled: false,
    });

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            cls.as_ptr(),
            wide("Snip Overlay").as_ptr(),
            WS_POPUP | WS_VISIBLE,
            vx,
            vy,
            vw,
            vh,
            null_mut(),
            null_mut(),
            hinst,
            null(),
        )
    };
    if hwnd.is_null() {
        unsafe { DeleteObject(bg_bmp) };
        return None;
    }

    let ov_ptr: *mut OverlayState = &mut *ov;
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ov_ptr as isize);
        SetForegroundWindow(hwnd);
        InvalidateRect(hwnd, null(), 0);
    }

    let mut msg: MSG = unsafe { std::mem::zeroed() };
    while unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    unsafe { DeleteObject(bg_bmp) };
    if ov.cancelled {
        return None;
    }
    let r = ov.done_rect?;
    let w = r.right - r.left;
    let h = r.bottom - r.top;
    if w < 4 || h < 4 {
        return None;
    }
    Some(capture_rect_bgra(vx + r.left, vy + r.top, w, h))
}

unsafe extern "system" fn overlay_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut OverlayState;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    }
    let ov = unsafe { &mut *ptr };
    match msg {
        WM_ERASEBKGND => 1,
        WM_KEYDOWN if wp == VK_ESCAPE as usize => {
            ov.cancelled = true;
            unsafe { DestroyWindow(hwnd) };
            0
        }
        WM_RBUTTONDOWN => {
            ov.cancelled = true;
            unsafe { DestroyWindow(hwnd) };
            0
        }
        WM_LBUTTONDOWN => {
            let x = (lp & 0xFFFF) as i16 as i32;
            let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
            ov.dragging = true;
            ov.start = POINT { x, y };
            ov.cur = POINT { x, y };
            unsafe { SetCapture(hwnd) };
            0
        }
        WM_MOUSEMOVE if ov.dragging => {
            ov.cur = POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
            unsafe { InvalidateRect(hwnd, null(), 0) };
            0
        }
        WM_LBUTTONUP if ov.dragging => {
            ov.dragging = false;
            unsafe { ReleaseCapture() };
            ov.done_rect = Some(RECT {
                left: ov.start.x.min(ov.cur.x),
                top: ov.start.y.min(ov.cur.y),
                right: ov.start.x.max(ov.cur.x),
                bottom: ov.start.y.max(ov.cur.y),
            });
            unsafe { DestroyWindow(hwnd) };
            0
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            let mem = unsafe { CreateCompatibleDC(hdc) };
            let buf = unsafe { CreateCompatibleBitmap(hdc, ov.vw, ov.vh) };
            let old_buf = unsafe { SelectObject(mem, buf) };

            let bg_dc = unsafe { CreateCompatibleDC(hdc) };
            let old_bg = unsafe { SelectObject(bg_dc, ov.bg_bmp) };
            unsafe {
                BitBlt(mem, 0, 0, ov.vw, ov.vh, bg_dc, 0, 0, SRCCOPY);
                SelectObject(bg_dc, old_bg);
                DeleteDC(bg_dc);
            }

            if ov.dragging {
                let sel = RECT {
                    left: ov.start.x.min(ov.cur.x),
                    top: ov.start.y.min(ov.cur.y),
                    right: ov.start.x.max(ov.cur.x),
                    bottom: ov.start.y.max(ov.cur.y),
                };
                unsafe {
                    let br = CreateSolidBrush(C_ACCENT);
                    FrameRect(mem, &sel, br);
                    DeleteObject(br);
                }
            }

            unsafe {
                BitBlt(hdc, 0, 0, ov.vw, ov.vh, mem, 0, 0, SRCCOPY);
                SelectObject(mem, old_buf);
                DeleteObject(buf);
                DeleteDC(mem);
                EndPaint(hwnd, &ps);
            }
            0
        }
        WM_DESTROY => {
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                PostQuitMessage(0);
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn copy_to_clipboard(cap: &Capture) -> bool {
    let hdr_size = size_of::<BITMAPINFOHEADER>();
    let total = hdr_size + cap.bgra.len();
    unsafe {
        let hmem = GlobalAlloc(GMEM_MOVEABLE, total);
        if hmem.is_null() {
            return false;
        }
        let ptr = GlobalLock(hmem) as *mut u8;
        if ptr.is_null() {
            return false;
        }
        let hdr = BITMAPINFOHEADER {
            biSize: hdr_size as u32,
            biWidth: cap.width,
            biHeight: -cap.height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: cap.bgra.len() as u32,
            ..std::mem::zeroed()
        };
        copy_nonoverlapping((&hdr as *const BITMAPINFOHEADER).cast(), ptr, hdr_size);
        copy_nonoverlapping(cap.bgra.as_ptr(), ptr.add(hdr_size), cap.bgra.len());
        GlobalUnlock(hmem);

        if OpenClipboard(null_mut()) == 0 {
            return false;
        }
        EmptyClipboard();
        let ok = !SetClipboardData(CF_DIB, hmem).is_null();
        CloseClipboard();
        ok
    }
}

/// Converts top-down BGRA pixels into RGBA for PNG encoding.
pub fn bgra_to_rgba(bgra: &[u8]) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(bgra.len());
    for px in bgra.chunks_exact(4) {
        rgba.push(px[2]);
        rgba.push(px[1]);
        rgba.push(px[0]);
        rgba.push(255);
    }
    rgba
}

fn save_png_dialog(hwnd: HWND, cap: &Capture) -> Result<Option<String>, String> {
    let mut buf = [0u16; 520];
    for (i, c) in "YuukaaSnip.png".encode_utf16().enumerate() {
        buf[i] = c;
    }
    let filter: Vec<u16> = "PNG Image (*.png)\0*.png\0All Files (*.*)\0*.*\0\0".encode_utf16().collect();
    let def_ext = wide("png");
    let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    ofn.lStructSize = size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = hwnd;
    ofn.lpstrFilter = filter.as_ptr();
    ofn.lpstrFile = buf.as_mut_ptr();
    ofn.nMaxFile = buf.len() as u32;
    ofn.lpstrDefExt = def_ext.as_ptr();
    ofn.Flags = OFN_OVERWRITEPROMPT;

    if unsafe { GetSaveFileNameW(&mut ofn) } == 0 {
        return Ok(None);
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let path = String::from_utf16_lossy(&buf[..len]);
    let rgba = bgra_to_rgba(&cap.bgra);
    image::save_buffer(&path, &rgba, cap.width as u32, cap.height as u32, image::ColorType::Rgba8).map_err(|e| e.to_string())?;
    Ok(Some(path))
}

/// Computes centered fit rectangle preserving aspect ratio inside `(area_w, area_h)`.
pub fn fit_rect(img_w: i32, img_h: i32, area_w: i32, area_h: i32) -> (i32, i32, i32, i32) {
    if img_w <= 0 || img_h <= 0 || area_w <= 0 || area_h <= 0 {
        return (0, 0, area_w.max(1), area_h.max(1));
    }
    let sx = area_w as f64 / img_w as f64;
    let sy = area_h as f64 / img_h as f64;
    let scale = sx.min(sy);
    let dw = (img_w as f64 * scale).round() as i32;
    let dh = (img_h as f64 * scale).round() as i32;
    let dx = (area_w - dw) / 2;
    let dy = (area_h - dh) / 2;
    (dx, dy, dw.max(1), dh.max(1))
}

fn print_capture(hwnd: HWND, cap: &Capture) -> Result<bool, String> {
    let mut pd: PRINTDLGW = unsafe { std::mem::zeroed() };
    pd.lStructSize = size_of::<PRINTDLGW>() as u32;
    pd.hwndOwner = hwnd;
    pd.Flags = PD_RETURNDC;
    if unsafe { PrintDlgW(&mut pd) } == 0 || pd.hDC.is_null() {
        return Ok(false);
    }

    let hdc = pd.hDC;
    let doc_name = wide("YuukaaSnip Capture");
    let di = DOCINFOW {
        cbSize: size_of::<DOCINFOW>() as i32,
        lpszDocName: doc_name.as_ptr(),
        lpszOutput: null(),
        lpszDatatype: null(),
        fwType: 0,
    };

    unsafe {
        if StartDocW(hdc, &di) <= 0 {
            DeleteDC(hdc);
            return Err("StartDocW failed".into());
        }
        StartPage(hdc);
        let page_w = GetDeviceCaps(hdc, HORZRES as i32);
        let page_h = GetDeviceCaps(hdc, VERTRES as i32);
        let margin_x = page_w / 20;
        let margin_y = page_h / 20;
        let (dx, dy, dw, dh) = fit_rect(cap.width, cap.height, page_w - margin_x * 2, page_h - margin_y * 2);

        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = cap.width;
        bi.bmiHeader.biHeight = -cap.height;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = BI_RGB;
        SetStretchBltMode(hdc, COLORONCOLOR);
        StretchDIBits(hdc, margin_x + dx, margin_y + dy, dw, dh, 0, 0, cap.width, cap.height, cap.bgra.as_ptr().cast(), &bi, DIB_RGB_COLORS, SRCCOPY);
        EndPage(hdc);
        EndDoc(hdc);
        DeleteDC(hdc);
    }
    Ok(true)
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

fn make_font(height: i32, bold: bool) -> HFONT {
    let face = wide("Segoe UI");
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
    let w = rc.right - rc.left;
    let h = rc.bottom - rc.top;
    let top_h = state.s(48);
    let bot_h = state.s(28);
    let f_ui = make_font(-state.s(13), false);
    let f_bold = make_font(-state.s(13), true);

    unsafe { SetBkMode(hdc, TRANSPARENT as i32) };
    fill_rect(hdc, rc, C_BG);

    fill_rect(hdc, RECT { left: 0, top: 0, right: w, bottom: top_h }, C_SURFACE);
    stroke_rect(hdc, RECT { left: 0, top: top_h - 1, right: w, bottom: top_h }, C_BORDER);

    let y = state.s(9);
    let bh = state.s(30);
    draw_btn(state, hdc, RECT { left: state.s(12), top: y, right: state.s(118), bottom: y + bh }, "Region Snip", BtnId::Region, true, f_bold);
    draw_btn(state, hdc, RECT { left: state.s(126), top: y, right: state.s(216), bottom: y + bh }, "Fullscreen", BtnId::Fullscreen, false, f_ui);
    draw_btn(state, hdc, RECT { left: state.s(224), top: y, right: state.s(304), bottom: y + bh }, "Delay 3s", BtnId::Delay3s, false, f_ui);

    draw_btn(state, hdc, RECT { left: w - state.s(262), top: y, right: w - state.s(182), bottom: y + bh }, "Copy", BtnId::Copy, false, f_ui);
    draw_btn(state, hdc, RECT { left: w - state.s(174), top: y, right: w - state.s(90), bottom: y + bh }, "Save PNG", BtnId::SavePng, false, f_ui);
    draw_btn(state, hdc, RECT { left: w - state.s(82), top: y, right: w - state.s(12), bottom: y + bh }, "Print", BtnId::Print, true, f_bold);

    let canvas = RECT { left: state.s(12), top: top_h + state.s(12), right: w - state.s(12), bottom: h - bot_h - state.s(12) };
    fill_rect(hdc, canvas, C_SURFACE);
    stroke_rect(hdc, canvas, C_BORDER);

    if let Some(ref cap) = state.capture {
        let cw = (canvas.right - canvas.left - 8).max(1);
        let ch = (canvas.bottom - canvas.top - 8).max(1);
        let (dx, dy, dw, dh) = fit_rect(cap.width, cap.height, cw, ch);
        let mut bi: BITMAPINFO = unsafe { std::mem::zeroed() };
        bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = cap.width;
        bi.bmiHeader.biHeight = -cap.height;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = BI_RGB;
        unsafe {
            SetStretchBltMode(hdc, HALFTONE);
            StretchDIBits(hdc, canvas.left + 4 + dx, canvas.top + 4 + dy, dw, dh, 0, 0, cap.width, cap.height, cap.bgra.as_ptr().cast(), &bi, DIB_RGB_COLORS, SRCCOPY);
        }
    } else {
        unsafe { SelectObject(hdc, f_ui) };
        draw_text(hdc, "No screenshot yet. Click 'Region Snip' or 'Fullscreen' to capture, then Print or Save PNG.", canvas, C_MUTED, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    }

    fill_rect(hdc, RECT { left: 0, top: h - bot_h, right: w, bottom: h }, C_SURFACE);
    stroke_rect(hdc, RECT { left: 0, top: h - bot_h, right: w, bottom: h - bot_h + 1 }, C_BORDER);
    unsafe { SelectObject(hdc, f_ui) };
    draw_text(hdc, &state.status, RECT { left: state.s(12), top: h - bot_h, right: w - state.s(12), bottom: h }, C_MUTED, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

    unsafe {
        DeleteObject(f_ui);
        DeleteObject(f_bold);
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
                state.handle_button(id);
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
    let cls = wide("YuukaaSnipWnd");
    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinst,
        hCursor: unsafe { LoadCursorW(null_mut(), IDC_ARROW) },
        lpszClassName: cls.as_ptr(),
        ..unsafe { std::mem::zeroed() }
    };
    unsafe { RegisterClassW(&wc) };

    let title = wide("YuukaaSnip — Created by Azis Maulana (Yuukaa Developer)");
    let hwnd = unsafe {
        CreateWindowExW(0, cls.as_ptr(), title.as_ptr(), WS_OVERLAPPEDWINDOW | WS_VISIBLE, CW_USEDEFAULT, CW_USEDEFAULT, 840, 540, null_mut(), null_mut(), hinst, null())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_bgra_to_rgba() {
        assert_eq!(bgra_to_rgba(&[10, 20, 30, 0]), vec![30, 20, 10, 255]);
    }

    #[test]
    fn fits_aspect_ratio_inside_bounds() {
        let (x, y, w, h) = fit_rect(1920, 1080, 800, 600);
        assert_eq!(x, 0);
        assert_eq!(w, 800);
        assert_eq!(h, 450);
        assert_eq!(y, 75);
    }
}
