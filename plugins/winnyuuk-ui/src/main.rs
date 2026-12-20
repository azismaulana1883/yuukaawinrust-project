#![cfg_attr(not(test), windows_subsystem = "windows")]
//! WinnYuuk Custom UI — Live Video Wallpaper, Icon Customizer & Windows Beautifier.
//! Created by Azis Maulana (Yuukaa Developer).

mod customizer;
mod scene_player;

use std::{
    path::PathBuf,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::{Dwm::DwmSetWindowAttribute, Gdi::*},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::Dialogs::{GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_PATHMUSTEXIST, OPENFILENAMEW},
        HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext},
        Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent},
        Shell::{BIF_RETURNONLYFSDIRS, BROWSEINFOW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, SHBrowseForFolderW, SHGetPathFromIDListW, Shell_NotifyIconW},
        WindowsAndMessaging::*,
    },
};

use customizer::{BeautifyState, DesktopIconTarget, LiveWallpaperCfg, ThemeFolderInfo};

const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_TRAY: u32 = WM_APP + 10;
const IDM_OPEN: usize = 1001;
const IDM_START_WP: usize = 1002;
const IDM_STOP_WP: usize = 1003;
const IDM_DARK: usize = 1004;
const IDM_ICONS: usize = 1005;
const IDM_EXIT: usize = 1006;
const TRAY_TOOLTIP: &str = "WinnYuuk Custom UI — Azis Maulana";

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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Wallpaper,
    Icons,
    Beautifier,
    About,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ActionId {
    TabWallpaper,
    TabIcons,
    TabBeautifier,
    TabAbout,
    PickVideo,
    LoadThemeFolder,
    ApplyThemePreview,
    ToggleFit,
    TogglePause,
    VolDown,
    VolUp,
    StartWallpaper,
    StopWallpaper,
    AutostartOn,
    AutostartOff,
    SelectDesktopTarget(DesktopIconTarget),
    PickAndSetDesktopIcon,
    RestoreDesktopIcons,
    PickFolderForIcon,
    PickIcoAndApplyFolder,
    ToggleDarkMode,
    ToggleTransparency,
    ToggleTaskbarCenter,
    ToggleDesktopIcons,
}

struct HitBox {
    rect: RECT,
    action: ActionId,
}

struct AppState {
    hwnd: HWND,
    dpi: u32,
    taskbar_created_msg: u32,
    tab: Tab,
    wp: LiveWallpaperCfg,
    theme_info: Option<ThemeFolderInfo>,
    icon_target: DesktopIconTarget,
    selected_folder: Option<PathBuf>,
    beautify: BeautifyState,
    status: String,
    hits: Vec<HitBox>,
    hover: Option<ActionId>,
}

impl AppState {
    fn new(hwnd: HWND, taskbar_created_msg: u32) -> Self {
        Self {
            hwnd,
            dpi: 96,
            taskbar_created_msg,
            tab: Tab::Wallpaper,
            wp: LiveWallpaperCfg::load(),
            theme_info: None,
            icon_target: DesktopIconTarget::ThisPc,
            selected_folder: None,
            beautify: customizer::read_beautify_state(),
            status: "Ready — WinnYuuk Custom UI (close minimizes to tray).".into(),
            hits: vec![],
            hover: None,
        }
    }

    fn s(&self, px: i32) -> i32 {
        (px * self.dpi as i32) / 96
    }

    fn trigger(&mut self, action: ActionId) {
        match action {
            ActionId::TabWallpaper => self.tab = Tab::Wallpaper,
            ActionId::TabIcons => self.tab = Tab::Icons,
            ActionId::TabBeautifier => {
                self.tab = Tab::Beautifier;
                self.beautify = customizer::read_beautify_state();
            }
            ActionId::TabAbout => self.tab = Tab::About,
            ActionId::PickVideo => {
                if let Some(p) = open_file_dialog(self.hwnd, "Video Files (*.mp4;*.mkv;*.webm;*.wmv)\0*.mp4;*.mkv;*.webm;*.wmv\0All Files (*.*)\0*.*\0\0") {
                    self.wp.video = p.to_string_lossy().into_owned();
                    let _ = self.wp.save();
                    self.status = format!("Selected video: {}", self.wp.video);
                }
            }
            ActionId::LoadThemeFolder => {
                if let Some(dir) = pick_folder_dialog(self.hwnd) {
                    match customizer::inspect_theme_folder(&dir) {
                        Ok(info) => {
                            self.theme_info = Some(info.clone());
                            if let Some(ref vid) = info.video_path {
                                self.wp.video = vid.to_string_lossy().into_owned();
                                match customizer::start_live_wallpaper(&self.wp) {
                                    Ok(msg) => self.status = format!("{} — {msg}", info.title),
                                    Err(e) => self.status = e,
                                }
                            } else if info.kind == "scene" {
                                match customizer::start_scene_wallpaper(&info.folder) {
                                    Ok(msg) => self.status = format!("{} — {msg}", info.title),
                                    Err(e) => self.status = e,
                                }
                            } else if info.preview_path.is_some() {
                                self.status = format!("Loaded static theme '{}'. Click 'Apply Preview'.", info.title);
                            } else {
                                self.status = format!("No .mp4/.webm or scene.pkg found in {}", dir.display());
                            }
                            unsafe { InvalidateRect(self.hwnd, null(), 0) };
                            return;
                        }
                        Err(e) => self.status = e,
                    }
                }
            }
            ActionId::ApplyThemePreview => {
                if let Some(ref info) = self.theme_info
                    && let Some(ref pv) = info.preview_path
                {
                    let _ = customizer::stop_live_wallpaper(&mut self.wp);
                    match customizer::set_static_wallpaper(pv) {
                        Ok(()) => self.status = format!("Applied preview wallpaper for '{}'.", info.title),
                        Err(e) => self.status = e,
                    }
                }
            }
            ActionId::ToggleFit => {
                self.wp.fit = !self.wp.fit;
                let _ = self.wp.save();
            }
            ActionId::TogglePause => {
                self.wp.pause_fullscreen = !self.wp.pause_fullscreen;
                let _ = self.wp.save();
            }
            ActionId::VolDown => {
                self.wp.volume = self.wp.volume.saturating_sub(10);
                let _ = self.wp.save();
            }
            ActionId::VolUp => {
                self.wp.volume = (self.wp.volume + 10).min(100);
                let _ = self.wp.save();
            }
            ActionId::StartWallpaper => {
                let res = if let Some(ref info) = self.theme_info
                    && info.kind == "scene"
                    && info.video_path.is_none()
                {
                    customizer::start_scene_wallpaper(&info.folder)
                } else {
                    customizer::start_live_wallpaper(&self.wp)
                };
                match res {
                    Ok(msg) => self.status = msg,
                    Err(e) => self.status = e,
                }
            }
            ActionId::StopWallpaper => match customizer::stop_live_wallpaper(&mut self.wp) {
                Ok(()) => self.status = "Live wallpaper stopped.".into(),
                Err(e) => self.status = e,
            },
            ActionId::AutostartOn => match customizer::set_wallpaper_autostart(true) {
                Ok(()) => self.status = "Live wallpaper enabled at Windows sign-in.".into(),
                Err(e) => self.status = e,
            },
            ActionId::AutostartOff => {
                let _ = customizer::set_wallpaper_autostart(false);
                self.status = "Live wallpaper removed from sign-in.".into();
            }
            ActionId::SelectDesktopTarget(t) => {
                self.icon_target = t;
                self.status = format!("Selected desktop icon: {}", t.label());
            }
            ActionId::PickAndSetDesktopIcon => {
                if let Some(ico) = open_file_dialog(self.hwnd, "Icon Files (*.ico)\0*.ico\0\0") {
                    match customizer::set_desktop_icon(self.icon_target, &ico) {
                        Ok(()) => self.status = format!("Updated {} icon.", self.icon_target.label()),
                        Err(e) => self.status = e,
                    }
                }
            }
            ActionId::RestoreDesktopIcons => {
                customizer::restore_desktop_icons();
                self.status = "Restored default Windows desktop icons.".into();
            }
            ActionId::PickFolderForIcon => {
                if let Some(folder) = pick_folder_dialog(self.hwnd) {
                    self.status = format!("Selected folder: {}", folder.display());
                    self.selected_folder = Some(folder);
                }
            }
            ActionId::PickIcoAndApplyFolder => {
                if let Some(ref folder) = self.selected_folder {
                    if let Some(ico) = open_file_dialog(self.hwnd, "Icon Files (*.ico)\0*.ico\0\0") {
                        match customizer::set_folder_icon(folder, &ico) {
                            Ok(()) => self.status = format!("Applied custom icon to {}", folder.display()),
                            Err(e) => self.status = e,
                        }
                    }
                } else {
                    self.status = "Pick a target folder first.".into();
                }
            }
            ActionId::ToggleDarkMode => {
                let next = !self.beautify.dark_mode;
                if customizer::set_dark_mode(next).is_ok() {
                    self.beautify.dark_mode = next;
                    self.status = format!("Windows theme set to {} Mode.", if next { "Dark" } else { "Light" });
                }
            }
            ActionId::ToggleTransparency => {
                let next = !self.beautify.transparency;
                if customizer::set_transparency(next).is_ok() {
                    self.beautify.transparency = next;
                    self.status = format!("Transparency effects {}.", if next { "enabled" } else { "disabled" });
                }
            }
            ActionId::ToggleTaskbarCenter => {
                let next = !self.beautify.taskbar_center;
                if customizer::set_taskbar_center(next).is_ok() {
                    self.beautify.taskbar_center = next;
                    self.status = format!("Taskbar alignment set to {}.", if next { "Center" } else { "Left" });
                }
            }
            ActionId::ToggleDesktopIcons => {
                let next = !self.beautify.show_desktop_icons;
                if customizer::set_desktop_icons_visible(next).is_ok() {
                    self.beautify.show_desktop_icons = next;
                    self.status = format!("Desktop icons {}.", if next { "shown" } else { "hidden" });
                }
            }
        }
        unsafe { InvalidateRect(self.hwnd, null(), 0) };
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn open_file_dialog(hwnd: HWND, filter_str: &str) -> Option<PathBuf> {
    let mut buf = [0u16; 520];
    let filter: Vec<u16> = filter_str.encode_utf16().collect();
    let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    ofn.lStructSize = size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = hwnd;
    ofn.lpstrFilter = filter.as_ptr();
    ofn.lpstrFile = buf.as_mut_ptr();
    ofn.nMaxFile = buf.len() as u32;
    ofn.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST;
    if unsafe { GetOpenFileNameW(&mut ofn) } == 0 {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..len])))
}

fn pick_folder_dialog(hwnd: HWND) -> Option<PathBuf> {
    let title = wide("Select folder to customize icon");
    let mut bi: BROWSEINFOW = unsafe { std::mem::zeroed() };
    bi.hwndOwner = hwnd;
    bi.lpszTitle = title.as_ptr();
    bi.ulFlags = BIF_RETURNONLYFSDIRS;
    let pidl = unsafe { SHBrowseForFolderW(&bi) };
    if pidl.is_null() {
        return None;
    }
    let mut buf = [0u16; 520];
    let ok = unsafe { SHGetPathFromIDListW(pidl, buf.as_mut_ptr()) } != 0;
    if !ok {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..len])))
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

fn draw_button(state: &mut AppState, hdc: HDC, r: RECT, label: &str, action: ActionId, primary: bool, font: HFONT) {
    let bg = if primary {
        if state.hover == Some(action) { 0x00FF964F } else { C_ACCENT }
    } else if state.hover == Some(action) {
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
    let w = rc.right - rc.left;
    let h = rc.bottom - rc.top;
    let rail_w = state.s(190);
    let top_h = state.s(46);
    let bot_h = state.s(28);

    let f_ui = make_font(-state.s(13), false);
    let f_bold = make_font(-state.s(14), true);
    let f_title = make_font(-state.s(16), true);
    let f_small = make_font(-state.s(12), false);

    unsafe { SetBkMode(hdc, TRANSPARENT as i32) };
    fill_rect(hdc, rc, C_BG);

    fill_rect(hdc, RECT { left: 0, top: 0, right: rail_w, bottom: h - bot_h }, C_SURFACE);
    stroke_rect(hdc, RECT { left: rail_w - 1, top: 0, right: rail_w, bottom: h - bot_h }, C_BORDER);

    unsafe { SelectObject(hdc, f_title) };
    draw_text(hdc, "WinnYuuk UI", RECT { left: state.s(16), top: state.s(12), right: rail_w - 8, bottom: state.s(40) }, C_TEXT, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

    let tabs = [
        ("Live Wallpaper", Tab::Wallpaper, ActionId::TabWallpaper),
        ("Icon Customizer", Tab::Icons, ActionId::TabIcons),
        ("Beautifier", Tab::Beautifier, ActionId::TabBeautifier),
        ("About", Tab::About, ActionId::TabAbout),
    ];
    for (i, (name, tab, act)) in tabs.iter().enumerate() {
        let y = state.s(56 + i as i32 * 38);
        let tr = RECT { left: state.s(8), top: y, right: rail_w - state.s(8), bottom: y + state.s(32) };
        let active = state.tab == *tab;
        if active {
            fill_rect(hdc, tr, C_SEL);
            fill_rect(hdc, RECT { left: tr.left, top: tr.top + 4, right: tr.left + 3, bottom: tr.bottom - 4 }, C_ACCENT);
        } else if state.hover == Some(*act) {
            fill_rect(hdc, tr, C_HOVER);
        }
        unsafe { SelectObject(hdc, if active { f_bold } else { f_ui }) };
        draw_text(hdc, name, RECT { left: tr.left + state.s(14), top: tr.top, right: tr.right, bottom: tr.bottom }, if active { C_TEXT } else { C_MUTED }, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        state.hits.push(HitBox { rect: tr, action: *act });
    }

    unsafe { SelectObject(hdc, f_small) };
    draw_text(hdc, "Created by Azis Maulana\n(Yuukaa Developer)", RECT { left: state.s(14), top: h - bot_h - state.s(44), right: rail_w - state.s(10), bottom: h - bot_h - state.s(8) }, C_MUTED, DT_LEFT | DT_WORDBREAK);

    fill_rect(hdc, RECT { left: rail_w, top: 0, right: w, bottom: top_h }, C_SURFACE);
    stroke_rect(hdc, RECT { left: rail_w, top: top_h - 1, right: w, bottom: top_h }, C_BORDER);
    unsafe { SelectObject(hdc, f_bold) };
    let hdr = match state.tab {
        Tab::Wallpaper => "Live Video Wallpaper (MP4 / MKV / WEBM)",
        Tab::Icons => "Desktop & Folder Icon Customizer",
        Tab::Beautifier => "Windows Appearance & Beautifier",
        Tab::About => "About WinnYuuk Custom UI",
    };
    draw_text(hdc, hdr, RECT { left: rail_w + state.s(16), top: 0, right: w - state.s(16), bottom: top_h }, C_TEXT, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

    let b = RECT { left: rail_w + state.s(16), top: top_h + state.s(16), right: w - state.s(16), bottom: h - bot_h - state.s(12) };
    match state.tab {
        Tab::Wallpaper => paint_wallpaper(state, hdc, b, f_ui, f_bold, f_small),
        Tab::Icons => paint_icons(state, hdc, b, f_ui, f_bold, f_small),
        Tab::Beautifier => paint_beautifier(state, hdc, b, f_ui, f_bold),
        Tab::About => paint_about(state, hdc, b, f_ui, f_bold, f_title),
    }

    fill_rect(hdc, RECT { left: 0, top: h - bot_h, right: w, bottom: h }, C_SURFACE);
    stroke_rect(hdc, RECT { left: 0, top: h - bot_h, right: w, bottom: h - bot_h + 1 }, C_BORDER);
    unsafe { SelectObject(hdc, f_small) };
    draw_text(hdc, &state.status, RECT { left: state.s(12), top: h - bot_h, right: w - state.s(12), bottom: h }, C_MUTED, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

    unsafe {
        DeleteObject(f_ui);
        DeleteObject(f_bold);
        DeleteObject(f_title);
        DeleteObject(f_small);
    }
}

fn paint_wallpaper(state: &mut AppState, hdc: HDC, b: RECT, f_ui: HFONT, f_bold: HFONT, f_small: HFONT) {
    let card = RECT { left: b.left, top: b.top, right: b.right, bottom: b.top + state.s(335) };
    fill_rect(hdc, card, C_SURFACE);
    stroke_rect(hdc, card, C_BORDER);

    unsafe { SelectObject(hdc, f_bold) };
    draw_text(hdc, "Video / Theme:", RECT { left: card.left + state.s(16), top: card.top + state.s(16), right: card.left + state.s(125), bottom: card.top + state.s(40) }, C_TEXT, DT_LEFT | DT_SINGLELINE);
    unsafe { SelectObject(hdc, f_ui) };
    let vtxt = if state.wp.video.is_empty() { "No video selected".to_string() } else { state.wp.video.clone() };
    draw_text(hdc, &vtxt, RECT { left: card.left + state.s(128), top: card.top + state.s(16), right: card.right - state.s(285), bottom: card.top + state.s(40) }, C_MUTED, DT_LEFT | DT_SINGLELINE);
    draw_button(state, hdc, RECT { left: card.right - state.s(275), top: card.top + state.s(12), right: card.right - state.s(140), bottom: card.top + state.s(42) }, "Load Theme Folder", ActionId::LoadThemeFolder, false, f_ui);
    draw_button(state, hdc, RECT { left: card.right - state.s(130), top: card.top + state.s(12), right: card.right - state.s(16), bottom: card.top + state.s(42) }, "Choose Video...", ActionId::PickVideo, false, f_ui);

    let y2 = card.top + state.s(62);
    let bh = state.s(30);
    draw_button(state, hdc, RECT { left: card.left + state.s(16), top: y2, right: card.left + state.s(160), bottom: y2 + bh }, if state.wp.fit { "Scale: Fit" } else { "Scale: Fill" }, ActionId::ToggleFit, false, f_ui);
    draw_button(state, hdc, RECT { left: card.left + state.s(170), top: y2, right: card.left + state.s(375), bottom: y2 + bh }, if state.wp.pause_fullscreen { "Auto-Pause Game: ON" } else { "Auto-Pause Game: OFF" }, ActionId::TogglePause, false, f_ui);

    draw_button(state, hdc, RECT { left: card.left + state.s(390), top: y2, right: card.left + state.s(430), bottom: y2 + bh }, "Vol -", ActionId::VolDown, false, f_ui);
    unsafe { SelectObject(hdc, f_bold) };
    draw_text(hdc, &format!("{}%", state.wp.volume), RECT { left: card.left + state.s(434), top: y2, right: card.left + state.s(484), bottom: y2 + bh }, C_TEXT, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    draw_button(state, hdc, RECT { left: card.left + state.s(488), top: y2, right: card.left + state.s(528), bottom: y2 + bh }, "Vol +", ActionId::VolUp, false, f_ui);

    let y3 = card.top + state.s(118);
    draw_button(state, hdc, RECT { left: card.left + state.s(16), top: y3, right: card.left + state.s(190), bottom: y3 + state.s(34) }, "Start Live Wallpaper", ActionId::StartWallpaper, true, f_bold);
    draw_button(state, hdc, RECT { left: card.left + state.s(200), top: y3, right: card.left + state.s(350), bottom: y3 + state.s(34) }, "Stop Wallpaper", ActionId::StopWallpaper, false, f_ui);

    let y4 = card.top + state.s(174);
    draw_button(state, hdc, RECT { left: card.left + state.s(16), top: y4, right: card.left + state.s(190), bottom: y4 + bh }, "Enable at Sign-in", ActionId::AutostartOn, false, f_ui);
    draw_button(state, hdc, RECT { left: card.left + state.s(200), top: y4, right: card.left + state.s(350), bottom: y4 + bh }, "Remove Sign-in", ActionId::AutostartOff, false, f_ui);

    unsafe { SelectObject(hdc, f_small) };
    let eng = if customizer::find_wallpaper_engine().is_some() {
        "Engine: rs-wallpaper.exe detected (Media Foundation hardware decoding)."
    } else {
        "Note: Place rs-wallpaper.exe next to WinnYuukUI.exe (x64) to play video wallpapers."
    };
    draw_text(hdc, eng, RECT { left: card.left + state.s(16), top: card.top + state.s(222), right: card.right - state.s(16), bottom: card.top + state.s(244) }, C_MUTED, DT_LEFT | DT_SINGLELINE);

    if let Some(info) = state.theme_info.clone() {
        let info_txt = format!("Theme: {}  [type: {}]", info.title, info.kind);
        unsafe { SelectObject(hdc, f_bold) };
        draw_text(hdc, &info_txt, RECT { left: card.left + state.s(16), top: card.top + state.s(252), right: card.right - state.s(190), bottom: card.top + state.s(276) }, C_GREEN, DT_LEFT | DT_SINGLELINE);
        if info.video_path.is_none() && info.kind != "scene" && info.preview_path.is_some() {
            draw_button(state, hdc, RECT { left: card.right - state.s(182), top: card.top + state.s(248), right: card.right - state.s(16), bottom: card.top + state.s(278) }, "Apply Static", ActionId::ApplyThemePreview, true, f_ui);
        }
        unsafe { SelectObject(hdc, f_small) };
        let hint = if info.kind == "video" {
            "4K/HD Video Wallpaper active via Media Foundation (rs-wallpaper.exe)."
        } else if info.kind == "scene" {
            "Live Scene active (animated sway + real-time Anurati/Quicksand clock)."
        } else {
            "Static theme image."
        };
        draw_text(hdc, hint, RECT { left: card.left + state.s(16), top: card.top + state.s(284), right: card.right - state.s(16), bottom: card.bottom - state.s(6) }, C_MUTED, DT_LEFT | DT_WORDBREAK);
    }
}

fn paint_icons(state: &mut AppState, hdc: HDC, b: RECT, f_ui: HFONT, f_bold: HFONT, f_small: HFONT) {
    let c1 = RECT { left: b.left, top: b.top, right: b.right, bottom: b.top + state.s(155) };
    fill_rect(hdc, c1, C_SURFACE);
    stroke_rect(hdc, c1, C_BORDER);

    unsafe { SelectObject(hdc, f_bold) };
    draw_text(hdc, "1. Replace Desktop System Icons", RECT { left: c1.left + state.s(16), top: c1.top + state.s(12), right: c1.right - state.s(16), bottom: c1.top + state.s(34) }, C_TEXT, DT_LEFT | DT_SINGLELINE);

    let targets = [
        DesktopIconTarget::ThisPc,
        DesktopIconTarget::RecycleBin,
        DesktopIconTarget::UserFiles,
        DesktopIconTarget::Network,
    ];
    let y1 = c1.top + state.s(46);
    for (i, t) in targets.iter().enumerate() {
        let x = c1.left + state.s(16 + i as i32 * 130);
        draw_button(state, hdc, RECT { left: x, top: y1, right: x + state.s(120), bottom: y1 + state.s(30) }, t.label(), ActionId::SelectDesktopTarget(*t), state.icon_target == *t, f_ui);
    }

    let y2 = c1.top + state.s(98);
    draw_button(state, hdc, RECT { left: c1.left + state.s(16), top: y2, right: c1.left + state.s(220), bottom: y2 + state.s(32) }, "Choose .ICO & Apply", ActionId::PickAndSetDesktopIcon, true, f_bold);
    draw_button(state, hdc, RECT { left: c1.left + state.s(232), top: y2, right: c1.left + state.s(415), bottom: y2 + state.s(32) }, "Restore Default Icons", ActionId::RestoreDesktopIcons, false, f_ui);

    // Folder icon card
    let c2 = RECT { left: b.left, top: c1.bottom + state.s(16), right: b.right, bottom: c1.bottom + state.s(155) };
    fill_rect(hdc, c2, C_SURFACE);
    stroke_rect(hdc, c2, C_BORDER);

    unsafe { SelectObject(hdc, f_bold) };
    draw_text(hdc, "2. Customize Any Folder Icon (desktop.ini)", RECT { left: c2.left + state.s(16), top: c2.top + state.s(12), right: c2.right - state.s(16), bottom: c2.top + state.s(34) }, C_TEXT, DT_LEFT | DT_SINGLELINE);
    unsafe { SelectObject(hdc, f_small) };
    let ftxt = state.selected_folder.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "No folder selected".into());
    draw_text(hdc, &ftxt, RECT { left: c2.left + state.s(16), top: c2.top + state.s(42), right: c2.right - state.s(16), bottom: c2.top + state.s(64) }, C_MUTED, DT_LEFT | DT_SINGLELINE);

    let y3 = c2.top + state.s(82);
    draw_button(state, hdc, RECT { left: c2.left + state.s(16), top: y3, right: c2.left + state.s(170), bottom: y3 + state.s(32) }, "Select Folder...", ActionId::PickFolderForIcon, false, f_ui);
    draw_button(state, hdc, RECT { left: c2.left + state.s(182), top: y3, right: c2.left + state.s(370), bottom: y3 + state.s(32) }, "Choose .ICO & Apply", ActionId::PickIcoAndApplyFolder, true, f_bold);
}

fn paint_beautifier(state: &mut AppState, hdc: HDC, b: RECT, f_ui: HFONT, f_bold: HFONT) {
    let card = RECT { left: b.left, top: b.top, right: b.right, bottom: b.top + state.s(230) };
    fill_rect(hdc, card, C_SURFACE);
    stroke_rect(hdc, card, C_BORDER);

    let items = [
        ("Windows Dark Mode", if state.beautify.dark_mode { "Dark" } else { "Light" }, state.beautify.dark_mode, ActionId::ToggleDarkMode),
        ("Transparency / Acrylic Effects", if state.beautify.transparency { "Enabled" } else { "Disabled" }, state.beautify.transparency, ActionId::ToggleTransparency),
        ("Windows Taskbar Alignment", if state.beautify.taskbar_center { "Center" } else { "Left" }, state.beautify.taskbar_center, ActionId::ToggleTaskbarCenter),
        ("Desktop Icons Visibility", if state.beautify.show_desktop_icons { "Visible" } else { "Hidden" }, state.beautify.show_desktop_icons, ActionId::ToggleDesktopIcons),
    ];
    for (i, (label, val, on, act)) in items.iter().enumerate() {
        let ry = card.top + state.s(16 + i as i32 * 48);
        let rr = RECT { left: card.left + state.s(14), top: ry, right: card.right - state.s(14), bottom: ry + state.s(40) };
        if i % 2 == 1 {
            fill_rect(hdc, rr, C_ROW_ALT);
        }
        unsafe { SelectObject(hdc, f_bold) };
        draw_text(hdc, label, RECT { left: rr.left + state.s(12), top: ry, right: rr.right - state.s(150), bottom: ry + state.s(40) }, C_TEXT, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        draw_button(state, hdc, RECT { left: rr.right - state.s(130), top: ry + state.s(5), right: rr.right - state.s(8), bottom: ry + state.s(35) }, val, *act, *on, f_ui);
    }
}

fn paint_about(state: &mut AppState, hdc: HDC, b: RECT, f_ui: HFONT, f_bold: HFONT, f_title: HFONT) {
    let card = RECT { left: b.left, top: b.top, right: b.right, bottom: b.top + state.s(220) };
    fill_rect(hdc, card, C_SURFACE);
    stroke_rect(hdc, card, C_BORDER);

    unsafe { SelectObject(hdc, f_title) };
    draw_text(hdc, "WinnYuuk Custom UI v0.2.11 (Native Win32 Rust)", RECT { left: card.left + state.s(18), top: card.top + state.s(18), right: card.right - state.s(18), bottom: card.top + state.s(44) }, C_TEXT, DT_LEFT | DT_SINGLELINE);
    unsafe { SelectObject(hdc, f_bold) };
    draw_text(hdc, "Created by Azis Maulana (Yuukaa Developer)", RECT { left: card.left + state.s(18), top: card.top + state.s(48), right: card.right - state.s(18), bottom: card.top + state.s(70) }, C_GREEN, DT_LEFT | DT_SINGLELINE);
    unsafe { SelectObject(hdc, f_ui) };
    draw_text(
        hdc,
        "- Live Video Wallpaper (MP4/MKV/WEBM via Media Foundation)\n- Desktop & Folder Icon Customizer (.ico + instant Explorer refresh)\n- Windows Beautifier (Dark/Light, Transparency, Taskbar Alignment, Desktop Icons)\n- Supports Windows 10/11 32-bit & 64-bit, with MSI auto-upgrade",
        RECT { left: card.left + state.s(18), top: card.top + state.s(82), right: card.right - state.s(18), bottom: card.bottom - state.s(16) },
        C_MUTED,
        DT_LEFT | DT_WORDBREAK,
    );
}

fn encode_tray_tip(tip: &str) -> [u16; 128] {
    let mut buf = [0u16; 128];
    for (i, c) in tip.encode_utf16().take(buf.len() - 1).enumerate() {
        buf[i] = c;
    }
    buf
}

fn add_tray_icon(hwnd: HWND) {
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = 1;
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY;
    nid.hIcon = unsafe { LoadIconW(GetModuleHandleW(null()), 1 as _) };
    nid.szTip = encode_tray_tip(TRAY_TOOLTIP);
    unsafe { Shell_NotifyIconW(NIM_ADD, &nid) };
}

fn remove_tray_icon(hwnd: HWND) {
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = 1;
    unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) };
}

fn show_tray_menu(state: &mut AppState, hwnd: HWND) {
    state.beautify = customizer::read_beautify_state();
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        AppendMenuW(menu, MF_STRING, IDM_OPEN, wide("Open WinnYuuk UI").as_ptr());
        AppendMenuW(menu, MF_STRING, IDM_START_WP, wide("Start / Replay Live Wallpaper").as_ptr());
        AppendMenuW(menu, MF_STRING, IDM_STOP_WP, wide("Stop Live Wallpaper").as_ptr());
        let dark_lbl = if state.beautify.dark_mode { "Switch to Light Mode" } else { "Switch to Dark Mode" };
        AppendMenuW(menu, MF_STRING, IDM_DARK, wide(dark_lbl).as_ptr());
        let icon_lbl = if state.beautify.show_desktop_icons { "Hide Desktop Icons" } else { "Show Desktop Icons" };
        AppendMenuW(menu, MF_STRING, IDM_ICONS, wide(icon_lbl).as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, IDM_EXIT, wide("Exit WinnYuuk UI (Stop Wallpaper)").as_ptr());

        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd);
        TrackPopupMenu(menu, TPM_RIGHTALIGN | TPM_BOTTOMALIGN, pt.x, pt.y, 0, hwnd, null());
        DestroyMenu(menu);
    }
}

fn restore_from_tray(state: &mut AppState, hwnd: HWND) {
    state.beautify = customizer::read_beautify_state();
    unsafe {
        ShowWindow(hwnd, SW_RESTORE);
        SetForegroundWindow(hwnd);
        InvalidateRect(hwnd, null(), 0);
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut AppState;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    }
    let state = unsafe { &mut *ptr };
    if state.taskbar_created_msg != 0 && msg == state.taskbar_created_msg {
        add_tray_icon(hwnd);
        return 0;
    }
    match msg {
        WM_ERASEBKGND => 1,
        WM_MOUSEMOVE => {
            let x = (lp & 0xFFFF) as i16 as i32;
            let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
            let hit = state.hits.iter().find(|h| x >= h.rect.left && x < h.rect.right && y >= h.rect.top && y < h.rect.bottom).map(|h| h.action);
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
            if let Some(act) = state.hits.iter().find(|h| x >= h.rect.left && x < h.rect.right && y >= h.rect.top && y < h.rect.bottom).map(|h| h.action) {
                state.trigger(act);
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
        WM_CLOSE => {
            // Keep UI alive in System Tray for both Installer and TravelPack builds.
            unsafe { ShowWindow(hwnd, SW_HIDE) };
            0
        }
        WM_TRAY => {
            let ev = (lp & 0xFFFF) as u32;
            if ev == WM_LBUTTONUP || ev == WM_LBUTTONDBLCLK {
                restore_from_tray(state, hwnd);
            } else if ev == WM_RBUTTONUP {
                show_tray_menu(state, hwnd);
            }
            0
        }
        WM_COMMAND => {
            match wp & 0xFFFF {
                IDM_OPEN => restore_from_tray(state, hwnd),
                IDM_START_WP => state.trigger(ActionId::StartWallpaper),
                IDM_STOP_WP => state.trigger(ActionId::StopWallpaper),
                IDM_DARK => {
                    state.beautify = customizer::read_beautify_state();
                    state.trigger(ActionId::ToggleDarkMode);
                }
                IDM_ICONS => {
                    state.beautify = customizer::read_beautify_state();
                    state.trigger(ActionId::ToggleDesktopIcons);
                }
                IDM_EXIT => {
                    customizer::halt_live_wallpaper();
                    unsafe { DestroyWindow(hwnd) };
                }
                _ => {}
            }
            0
        }
        WM_DESTROY => {
            remove_tray_icon(hwnd);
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
    if std::env::args().any(|a| a == "--scene") {
        scene_player::run_scene_mode();
        return;
    }
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let hinst: HINSTANCE = unsafe { GetModuleHandleW(null()) };
    let cls = wide("WinnYuukUIWnd");
    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinst,
        hCursor: unsafe { LoadCursorW(null_mut(), IDC_ARROW) },
        lpszClassName: cls.as_ptr(),
        ..unsafe { std::mem::zeroed() }
    };
    unsafe { RegisterClassW(&wc) };

    let title = wide("WinnYuuk Custom UI — Created by Azis Maulana (Yuukaa Developer)");
    let hwnd = unsafe {
        CreateWindowExW(0, cls.as_ptr(), title.as_ptr(), WS_OVERLAPPEDWINDOW | WS_VISIBLE, CW_USEDEFAULT, CW_USEDEFAULT, 860, 520, null_mut(), null_mut(), hinst, null())
    };
    if hwnd.is_null() {
        return;
    }
    let dark: i32 = 1;
    unsafe { DwmSetWindowAttribute(hwnd, 20, (&dark as *const i32).cast(), 4) };
    let taskbar_created = unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) };
    let mut state = Box::new(AppState::new(hwnd, taskbar_created));
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi > 0 {
        state.dpi = dpi;
    }
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as _);
        add_tray_icon(hwnd);
    }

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
    fn tray_tooltip_is_null_terminated_and_truncated() {
        let short = encode_tray_tip(TRAY_TOOLTIP);
        assert_eq!(short[127], 0);
        assert!(short.iter().position(|&c| c == 0).unwrap() < 128);

        let long = "A".repeat(200);
        let enc = encode_tray_tip(&long);
        assert_eq!(enc[127], 0);
        assert_eq!(enc.iter().position(|&c| c == 0), Some(127));
    }
}
