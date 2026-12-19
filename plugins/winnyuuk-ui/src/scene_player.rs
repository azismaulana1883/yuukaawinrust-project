use crate::customizer;

use std::{
    env, fs,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::{COLORREF, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, RECT, SYSTEMTIME, WPARAM},
    Graphics::Gdi::*,
    System::{
        LibraryLoader::GetModuleHandleW,
        SystemInformation::GetLocalTime,
        Threading::GetCurrentProcessId,
    },
    UI::{
        HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext},
        WindowsAndMessaging::*,
    },
};

const TIMER_FRAME: usize = 1;

struct SceneState {
    w: i32,
    h: i32,
    img_w: i32,
    img_h: i32,
    bg_bmp: HBITMAP,
    start: Instant,
    has_anurati: bool,
    has_quicksand: bool,
    _font_handles: Vec<HANDLE>,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Finds the desktop WorkerW window behind the desktop icons.
fn desktop_host() -> Option<HWND> {
    unsafe {
        let progman = wide("Progman");
        let worker = wide("WorkerW");
        let p = FindWindowW(progman.as_ptr(), null());
        if p.is_null() {
            return None;
        }
        SendMessageTimeoutW(p, 0x052C, 0xD, 1, SMTO_ABORTIFHUNG, 1000, null_mut());
        let child = FindWindowExW(p, null_mut(), worker.as_ptr(), null());
        if !child.is_null() {
            return Some(child);
        }
        unsafe extern "system" fn find(w: HWND, out: LPARAM) -> i32 {
            unsafe {
                let view = wide("SHELLDLL_DefView");
                if FindWindowExW(w, null_mut(), view.as_ptr(), null()).is_null() {
                    return 1;
                }
                *(out as *mut HWND) = FindWindowExW(null_mut(), w, wide("WorkerW").as_ptr(), null());
                0
            }
        }
        let mut target: HWND = null_mut();
        EnumWindows(Some(find), (&mut target as *mut HWND) as LPARAM);
        if target.is_null() { Some(p) } else { Some(target) }
    }
}

/// Extracts all `.otf` / `.ttf` fonts from `scene.pkg` and registers them in-memory.
fn load_pkg_fonts(pkg: &[u8]) -> (Vec<HANDLE>, bool, bool) {
    let mut handles = vec![];
    let mut has_anurati = false;
    let mut has_quicksand = false;
    let mut pos = 0usize;
    let Some(magic_len) = pkg.get(0..4).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes) else {
        return (handles, false, false);
    };
    pos += 4 + magic_len as usize;
    let Some(count) = pkg.get(pos..pos + 4).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes) else {
        return (handles, false, false);
    };
    pos += 4;
    let mut entries = vec![];
    for _ in 0..count {
        let Some(nl) = pkg.get(pos..pos + 4).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes) else {
            return (handles, false, false);
        };
        pos += 4;
        let name = pkg.get(pos..pos + nl as usize).and_then(|b| std::str::from_utf8(b).ok()).unwrap_or("");
        pos += nl as usize;
        let Some(off) = pkg.get(pos..pos + 4).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes) else {
            return (handles, false, false);
        };
        let Some(sz) = pkg.get(pos + 4..pos + 8).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes) else {
            return (handles, false, false);
        };
        pos += 8;
        entries.push((name.to_ascii_lowercase(), off as usize, sz as usize));
    }
    let data_start = pos;
    for (name, off, sz) in entries {
        if !(name.ends_with(".otf") || name.ends_with(".ttf")) {
            continue;
        }
        if let Some(bytes) = pkg.get(data_start + off..data_start + off + sz) {
            let installed = 0u32;
            let h = unsafe { AddFontMemResourceEx(bytes.as_ptr().cast(), bytes.len() as u32, null_mut(), &installed) };
            if !h.is_null() {
                handles.push(h);
                if name.contains("anurati") {
                    has_anurati = true;
                }
                if name.contains("quicksand") {
                    has_quicksand = true;
                }
            }
        }
    }
    (handles, has_anurati, has_quicksand)
}

fn create_bg_bitmap(img_bytes: &[u8]) -> Option<(HBITMAP, i32, i32)> {
    let decoded = image::load_from_memory(img_bytes).ok()?.to_rgba8();
    let (iw, ih) = (decoded.width() as i32, decoded.height() as i32);
    let mut bgra = Vec::with_capacity((iw * ih * 4) as usize);
    for px in decoded.chunks_exact(4) {
        bgra.push(px[2]);
        bgra.push(px[1]);
        bgra.push(px[0]);
        bgra.push(px[3]);
    }
    unsafe {
        let sdc = GetDC(null_mut());
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = iw;
        bi.bmiHeader.biHeight = -ih;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = BI_RGB;
        let bmp = CreateDIBitmap(sdc, &bi.bmiHeader, CBM_INIT as u32, bgra.as_ptr().cast(), &bi, DIB_RGB_COLORS);
        ReleaseDC(null_mut(), sdc);
        if bmp.is_null() { None } else { Some((bmp, iw, ih)) }
    }
}

fn is_fullscreen_foreground(sw: i32, sh: i32) -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_null() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, &mut pid);
        if pid == GetCurrentProcessId() {
            return false;
        }
        let mut cls = [0u16; 64];
        let n = GetClassNameW(fg, cls.as_mut_ptr(), cls.len() as i32);
        let cname = String::from_utf16_lossy(&cls[..n.max(0) as usize]);
        if cname == "Progman" || cname == "WorkerW" {
            return false;
        }
        let mut r: RECT = std::mem::zeroed();
        if GetWindowRect(fg, &mut r) == 0 {
            return false;
        }
        (r.right - r.left) >= sw && (r.bottom - r.top) >= sh
    }
}

fn format_clock_lines(st: &SYSTEMTIME) -> (String, String, String) {
    let day = match st.wDayOfWeek {
        0 => "S U N D A Y",
        1 => "M O N D A Y",
        2 => "T U E S D A Y",
        3 => "W E D N E S D A Y",
        4 => "T H U R S D A Y",
        5 => "F R I D A Y",
        _ => "S A T U R D A Y",
    };
    let month = match st.wMonth {
        1 => "JAN",
        2 => "FEB",
        3 => "MAR",
        4 => "APR",
        5 => "MAY",
        6 => "JUN",
        7 => "JUL",
        8 => "AUG",
        9 => "SEP",
        10 => "OCT",
        11 => "NOV",
        _ => "DEC",
    };
    let date = format!("{:02} {month} {}", st.wDay, st.wYear);
    let time = format!("-{:02}:{:02}-", st.wHour, st.wMinute);
    (day.into(), date, time)
}

fn draw_shadow_text(hdc: HDC, text: &str, r: RECT, color: COLORREF, font: HFONT) {
    let w: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        SelectObject(hdc, font);
        let mut sr = RECT { left: r.left + 2, top: r.top + 3, right: r.right + 2, bottom: r.bottom + 3 };
        SetTextColor(hdc, 0x0015100D);
        DrawTextW(hdc, w.as_ptr(), w.len() as i32, &mut sr, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
        let mut tr = r;
        SetTextColor(hdc, color);
        DrawTextW(hdc, w.as_ptr(), w.len() as i32, &mut tr, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
    }
}

fn paint_scene(state: &SceneState, hdc: HDC) {
    let t = state.start.elapsed().as_secs_f64();
    // Smooth sinusoidal sway + subtle breathing zoom (mimics Wallpaper Engine foliage/camera sway).
    let zoom = 1.035 + 0.012 * (t * 0.65).sin();
    let src_w = ((state.img_w as f64) / zoom).round() as i32;
    let src_h = ((state.img_h as f64) / zoom).round() as i32;
    let max_dx = (state.img_w - src_w).max(0) / 2;
    let max_dy = (state.img_h - src_h).max(0) / 2;
    let sx = max_dx + ((max_dx as f64) * 0.75 * (t * 0.45).sin()).round() as i32;
    let sy = max_dy + ((max_dy as f64) * 0.75 * (t * 0.35).cos()).round() as i32;

    unsafe {
        let mem = CreateCompatibleDC(hdc);
        let buf = CreateCompatibleBitmap(hdc, state.w, state.h);
        let old_buf = SelectObject(mem, buf);

        let src_dc = CreateCompatibleDC(hdc);
        let old_src = SelectObject(src_dc, state.bg_bmp);
        SetStretchBltMode(mem, HALFTONE);
        StretchBlt(mem, 0, 0, state.w, state.h, src_dc, sx, sy, src_w, src_h, SRCCOPY);
        SelectObject(src_dc, old_src);
        DeleteDC(src_dc);

        // Live Day / Date / Clock overlay using extracted Anurati & Quicksand fonts.
        SetBkMode(mem, TRANSPARENT as i32);
        let mut st: SYSTEMTIME = std::mem::zeroed();
        GetLocalTime(&mut st);
        let (day, date, time) = format_clock_lines(&st);

        let day_face = wide(if state.has_anurati { "Anurati" } else { "Segoe UI" });
        let sub_face = wide(if state.has_quicksand { "Quicksand Bold" } else { "Segoe UI" });

        let cy = (state.h as f64 * 0.56) as i32 + (3.0 * (t * 0.8).sin()).round() as i32;
        let f_day = CreateFontW(-(state.h / 12).max(48), 0, 0, 0, FW_NORMAL as i32, 0, 0, 0, DEFAULT_CHARSET as u32, OUT_DEFAULT_PRECIS as u32, CLIP_DEFAULT_PRECIS as u32, CLEARTYPE_QUALITY as u32, DEFAULT_PITCH as u32, day_face.as_ptr());
        let f_sub = CreateFontW(-(state.h / 34).max(20), 0, 0, 0, FW_BOLD as i32, 0, 0, 0, DEFAULT_CHARSET as u32, OUT_DEFAULT_PRECIS as u32, CLIP_DEFAULT_PRECIS as u32, CLEARTYPE_QUALITY as u32, DEFAULT_PITCH as u32, sub_face.as_ptr());

        draw_shadow_text(mem, &day, RECT { left: 0, top: cy - 60, right: state.w, bottom: cy + 45 }, 0x00FFFFFF, f_day);
        draw_shadow_text(mem, &date, RECT { left: 0, top: cy + 48, right: state.w, bottom: cy + 84 }, 0x00F4EFEA, f_sub);
        draw_shadow_text(mem, &time, RECT { left: 0, top: cy + 86, right: state.w, bottom: cy + 122 }, 0x00F4EFEA, f_sub);

        DeleteObject(f_day);
        DeleteObject(f_sub);

        BitBlt(hdc, 0, 0, state.w, state.h, mem, 0, 0, SRCCOPY);
        SelectObject(mem, old_buf);
        DeleteObject(buf);
        DeleteDC(mem);
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut SceneState;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    }
    let state = unsafe { &mut *ptr };
    match msg {
        WM_ERASEBKGND => 1,
        WM_TIMER if wp == TIMER_FRAME => {
            if !is_fullscreen_foreground(state.w, state.h) {
                unsafe { InvalidateRect(hwnd, null(), 0) };
            }
            0
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            paint_scene(state, hdc);
            unsafe { EndPaint(hwnd, &ps) };
            0
        }
        WM_DESTROY => {
            unsafe {
                KillTimer(hwnd, TIMER_FRAME);
                DeleteObject(state.bg_bmp);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
                PostQuitMessage(0);
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn resolve_scene_dir() -> Option<PathBuf> {
    let args: Vec<String> = env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--dir")
        && let Some(p) = args.get(i + 1)
    {
        return Some(PathBuf::from(p));
    }
    let cfg = env::var_os("APPDATA").map(PathBuf::from)?.join(r"WinRust\scene_dir.txt");
    fs::read_to_string(cfg).ok().map(|s| PathBuf::from(s.trim())).filter(|p| p.is_dir())
}

pub fn run_scene_mode() {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let Some(dir) = resolve_scene_dir() else {
        return;
    };
    let pkg_path = Path::new(&dir).join("scene.pkg");
    let Ok(pkg) = fs::read(&pkg_path) else {
        return;
    };
    let Some(img_bytes) = customizer::parse_pkg_largest_image(&pkg) else {
        return;
    };
    let Some((bg_bmp, img_w, img_h)) = create_bg_bitmap(img_bytes) else {
        return;
    };
    let (font_handles, has_anurati, has_quicksand) = load_pkg_fonts(&pkg);

    let parent = desktop_host();
    let sw = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(1);
    let sh = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(1);
    let hinst: HINSTANCE = unsafe { GetModuleHandleW(null()) };
    let cls = wide("YuukaaSceneWnd");
    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinst,
        lpszClassName: cls.as_ptr(),
        ..unsafe { std::mem::zeroed() }
    };
    unsafe { RegisterClassW(&wc) };

    let hwnd = if let Some(p) = parent {
        unsafe {
            ShowWindow(p, SW_SHOW);
            let w = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                cls.as_ptr(),
                wide("YuukaaScene").as_ptr(),
                WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS,
                0,
                0,
                sw,
                sh,
                p,
                null_mut(),
                hinst,
                null(),
            );
            if !w.is_null() {
                SetWindowPos(w, null_mut(), 0, 0, sw, sh, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            }
            w
        }
    } else {
        unsafe {
            let w = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                cls.as_ptr(),
                wide("YuukaaScene").as_ptr(),
                WS_POPUP | WS_VISIBLE,
                0,
                0,
                sw,
                sh,
                null_mut(),
                null_mut(),
                hinst,
                null(),
            );
            if !w.is_null() {
                SetWindowPos(w, HWND_BOTTOM, 0, 0, sw, sh, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            }
            w
        }
    };
    if hwnd.is_null() {
        return;
    }
    let state = Box::new(SceneState {
        w: sw,
        h: sh,
        img_w,
        img_h,
        bg_bmp,
        start: Instant::now(),
        has_anurati,
        has_quicksand,
        _font_handles: font_handles,
    });
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as _);
        SetTimer(hwnd, TIMER_FRAME, 33, None);
    }

    let mut msg: MSG = unsafe { std::mem::zeroed() };
    while unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
