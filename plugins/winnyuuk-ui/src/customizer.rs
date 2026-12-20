//! Windows UI Customizer: Live Video Wallpaper, Desktop/Folder Icon Customizer, and Theme/Beautifier.
use std::{
    env, fs,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_SYSTEM, SetFileAttributesW},
    System::Registry::{
        HKEY_CURRENT_USER, KEY_QUERY_VALUE, REG_DWORD, REG_SZ, RRF_RT_REG_DWORD,
        RegCloseKey, RegCreateKeyW, RegDeleteTreeW, RegGetValueW, RegOpenKeyExW, RegSetValueExW,
    },
    UI::{
        Shell::{SHCNE_ASSOCCHANGED, SHCNF_FLUSH, SHCNF_IDLIST, SHChangeNotify},
        WindowsAndMessaging::{FindWindowExW, FindWindowW, HWND_BROADCAST, PostMessageW, SMTO_ABORTIFHUNG, SPI_SETDESKWALLPAPER, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SendMessageTimeoutW, SystemParametersInfoW, WM_CLOSE, WM_COMMAND, WM_SETTINGCHANGE},
    },
};

const NO_WINDOW: u32 = 0x0800_0000;
const PERSONALIZE_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
const EXPLORER_ADV_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// Live video wallpaper configuration (compatible with `rs-wallpaper.exe` at `%APPDATA%\WinRust\wallpaper.txt`).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LiveWallpaperCfg {
    pub volume: u32,
    pub speed: u32,
    pub fit: bool,
    pub pause_fullscreen: bool,
    pub video: String,
}

impl Default for LiveWallpaperCfg {
    fn default() -> Self {
        Self {
            volume: 0,
            speed: 100,
            fit: false,
            pause_fullscreen: true,
            video: String::new(),
        }
    }
}

impl LiveWallpaperCfg {
    pub fn parse(s: &str) -> Self {
        let mut c = Self::default();
        for (k, v) in s.lines().filter_map(|l| l.split_once('=')) {
            match k.trim() {
                "volume" => c.volume = v.trim().parse().map_or(c.volume, |n: u32| n.min(100)),
                "speed" => c.speed = v.trim().parse().map_or(c.speed, |n: u32| n.clamp(25, 200)),
                "fit" => c.fit = v.trim() == "1",
                "pause" => c.pause_fullscreen = v.trim() == "1",
                "video" => c.video = v.trim().to_string(),
                _ => {}
            }
        }
        c
    }

    pub fn serialize(&self) -> String {
        format!(
            "volume={}\nspeed={}\nfit={}\npause={}\nvideo={}\n",
            self.volume,
            self.speed,
            u8::from(self.fit),
            u8::from(self.pause_fullscreen),
            self.video
        )
    }

    pub fn config_path() -> Option<PathBuf> {
        env::var_os("APPDATA").map(|p| PathBuf::from(p).join(r"WinRust\wallpaper.txt"))
    }

    pub fn load() -> Self {
        Self::config_path()
            .and_then(|p| fs::read_to_string(p).ok())
            .map(|s| Self::parse(&s))
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let p = Self::config_path().ok_or_else(|| "APPDATA not found".to_string())?;
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let tmp = p.with_extension("tmp");
        fs::write(&tmp, self.serialize()).map_err(|e| e.to_string())?;
        fs::rename(&tmp, &p).map_err(|e| e.to_string())
    }
}

/// Finds `rs-wallpaper.exe` next to `WinnYuukUI.exe` or in WinRust Program Files.
pub fn find_wallpaper_engine() -> Option<PathBuf> {
    if let Ok(me) = env::current_exe()
        && let Some(dir) = me.parent()
    {
        let local = dir.join("rs-wallpaper.exe");
        if local.is_file() {
            return Some(local);
        }
    }
    if let Some(pf) = env::var_os("ProgramFiles").map(PathBuf::from) {
        let installed = pf.join(r"rust-settings\rs-wallpaper.exe");
        if installed.is_file() {
            return Some(installed);
        }
    }
    None
}

pub fn start_live_wallpaper(cfg: &LiveWallpaperCfg) -> Result<String, String> {
    if cfg.video.is_empty() || !Path::new(&cfg.video).is_file() {
        return Err("Select a valid video file (.mp4, .mkv, .webm, .wmv) first.".into());
    }
    close_scene_windows();
    let _ = Command::new("taskkill")
        .args(["/IM", "rs-wallpaper.exe", "/F"])
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    cfg.save()?;
    let Some(engine) = find_wallpaper_engine() else {
        return Err("rs-wallpaper.exe engine not found next to WinnYuukUI.exe.".into());
    };
    Command::new(&engine)
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to start rs-wallpaper.exe: {e}"))?;
    Ok(format!("Live video playing: {}", Path::new(&cfg.video).file_name().unwrap_or_default().to_string_lossy()))
}

fn close_scene_windows() {
    let cls = wide("YuukaaSceneWnd");
    unsafe {
        let mut h = FindWindowW(cls.as_ptr(), null());
        while !h.is_null() {
            PostMessageW(h, WM_CLOSE, 0, 0);
            h = windows_sys::Win32::UI::WindowsAndMessaging::FindWindowExW(null_mut(), h, cls.as_ptr(), null());
        }
    }
}

/// Stops any active live video (`rs-wallpaper.exe`) or scene wallpaper windows without clearing saved config.
pub fn halt_live_wallpaper() {
    close_scene_windows();
    let _ = Command::new("taskkill")
        .args(["/IM", "rs-wallpaper.exe", "/F"])
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

pub fn stop_live_wallpaper(cfg: &mut LiveWallpaperCfg) -> Result<(), String> {
    cfg.video.clear();
    cfg.save()?;
    halt_live_wallpaper();
    Ok(())
}

/// Starts `WinnYuukUI.exe --scene --dir <folder>` for a Wallpaper Engine `scene.pkg` folder.
pub fn start_scene_wallpaper(dir: &Path) -> Result<String, String> {
    if !dir.join("scene.pkg").is_file() {
        return Err("scene.pkg not found in selected theme folder.".into());
    }
    let out_dir = env::var_os("APPDATA").map(PathBuf::from).ok_or_else(|| "APPDATA not found".to_string())?.join("WinRust");
    fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
    fs::write(out_dir.join("scene_dir.txt"), dir.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;

    close_scene_windows();
    let _ = Command::new("taskkill")
        .args(["/IM", "rs-wallpaper.exe", "/F"])
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    let me = env::current_exe().map_err(|e| e.to_string())?;
    Command::new(me)
        .args(["--scene", "--dir", &dir.to_string_lossy()])
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to start scene wallpaper: {e}"))?;

    Ok("Live Scene Wallpaper started (animated sway + live clock/date)!".into())
}

/// Parsed metadata from a theme folder (Wallpaper Engine `project.json` or plain video folder).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeFolderInfo {
    pub folder: PathBuf,
    pub title: String,
    pub kind: String,
    pub video_path: Option<PathBuf>,
    pub preview_path: Option<PathBuf>,
}

/// Extracts a top-level (brace depth 1) string value for `"key" : "value"` from `project.json`.
pub fn json_str_field(json: &str, key: &str) -> Option<String> {
    let bytes = json.as_bytes();
    let needle = format!("\"{key}\"");
    let nb = needle.as_bytes();
    let mut depth = 0i32;
    let mut in_str = false;
    let mut esc = false;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'{' => depth += 1,
            b'}' => depth -= 1,
            b'"' => {
                if depth == 1 && bytes[i..].starts_with(nb) {
                    let rest = &json[i + nb.len()..];
                    if let Some(colon) = rest.find(':') {
                        let after = rest[colon + 1..].trim_start();
                        if let Some(stripped) = after.strip_prefix('"') {
                            let mut out = String::new();
                            let mut e = false;
                            for ch in stripped.chars() {
                                if e {
                                    out.push(ch);
                                    e = false;
                                } else if ch == '\\' {
                                    e = true;
                                } else if ch == '"' {
                                    return Some(out);
                                } else {
                                    out.push(ch);
                                }
                            }
                        }
                    }
                }
                in_str = true;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Inspects a theme folder (such as `G:\Download\Alya` or a video wallpaper folder).
pub fn inspect_theme_folder(dir: &Path) -> Result<ThemeFolderInfo, String> {
    if !dir.is_dir() {
        return Err("Selected path is not a folder.".into());
    }
    let pjson = dir.join("project.json");
    let mut title = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Theme".into());
    let mut kind = "folder".to_string();
    let mut video_path = None;
    let mut preview_path = None;

    if let Ok(txt) = fs::read_to_string(&pjson) {
        if let Some(t) = json_str_field(&txt, "title") {
            title = t;
        }
        if let Some(k) = json_str_field(&txt, "type") {
            kind = k;
        }
        if let Some(f) = json_str_field(&txt, "file") {
            let cand = dir.join(&f);
            if cand.is_file() && is_video_ext(&cand) {
                video_path = Some(cand);
            }
        }
        if let Some(pv) = json_str_field(&txt, "preview") {
            let cand = dir.join(&pv);
            if cand.is_file() {
                preview_path = Some(cand);
            }
        }
    }

    if video_path.is_none()
        && let Ok(entries) = fs::read_dir(dir)
    {
        for e in entries.flatten() {
            let p = e.path();
            if p.is_file() && is_video_ext(&p) {
                video_path = Some(p);
                if kind == "folder" {
                    kind = "video".into();
                }
                break;
            }
        }
    }
    if video_path.is_some() {
        kind = "video".into();
    } else if dir.join("scene.pkg").is_file() {
        kind = "scene".into();
    }
    if preview_path.is_none() && dir.join("scene.pkg").is_file()
        && let Ok(extracted) = extract_scene_pkg_wallpaper(dir)
    {
        preview_path = Some(extracted);
    } else if dir.join("scene.pkg").is_file()
        && let Ok(extracted) = extract_scene_pkg_wallpaper(dir)
    {
        // Prefer full-resolution artwork from scene.pkg over low-res thumbnail preview.jpg.
        preview_path = Some(extracted);
    }
    if video_path.is_some() {
        kind = "video".into();
    } else if dir.join("scene.pkg").is_file() {
        kind = "scene".into();
    }
    if preview_path.is_none() && dir.join("scene.pkg").is_file() {
        for name in ["preview.jpg", "preview.png"] {
            let cand = dir.join(name);
            if cand.is_file() {
                preview_path = Some(cand);
                break;
            }
        }
    }

    Ok(ThemeFolderInfo { folder: dir.to_path_buf(), title, kind, video_path, preview_path })
}

fn is_video_ext(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "mp4" | "mkv" | "webm" | "wmv"))
}

/// Extracts the largest embedded PNG/JPG from a Wallpaper Engine `scene.pkg` (`PKGV...` + `.tex`).
pub fn extract_scene_pkg_wallpaper(dir: &Path) -> Result<PathBuf, String> {
    let pkg = fs::read(dir.join("scene.pkg")).map_err(|e| e.to_string())?;
    let img_bytes = parse_pkg_largest_image(&pkg).ok_or_else(|| "No embedded PNG/JPG found in scene.pkg".to_string())?;
    let ext = if img_bytes.starts_with(b"\x89PNG") { "png" } else { "jpg" };
    let out_dir = env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(env::temp_dir).join("WinRust");
    fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
    let out_path = out_dir.join(format!("scene_wallpaper.{ext}"));
    fs::write(&out_path, img_bytes).map_err(|e| e.to_string())?;
    Ok(out_path)
}

/// Parses `PKGV` container bytes and returns the largest embedded PNG or JPEG slice from `.tex` entries.
pub fn parse_pkg_largest_image(pkg: &[u8]) -> Option<&[u8]> {
    let mut pos = 0usize;
    let magic_len = u32::from_le_bytes(pkg.get(pos..pos + 4)?.try_into().ok()?) as usize;
    pos += 4 + magic_len;
    let count = u32::from_le_bytes(pkg.get(pos..pos + 4)?.try_into().ok()?) as usize;
    pos += 4;

    let mut entries = Vec::with_capacity(count.min(1024));
    for _ in 0..count {
        let name_len = u32::from_le_bytes(pkg.get(pos..pos + 4)?.try_into().ok()?) as usize;
        pos += 4;
        let name = std::str::from_utf8(pkg.get(pos..pos + name_len)?).unwrap_or("");
        pos += name_len;
        let off = u32::from_le_bytes(pkg.get(pos..pos + 4)?.try_into().ok()?) as usize;
        let size = u32::from_le_bytes(pkg.get(pos + 4..pos + 8)?.try_into().ok()?) as usize;
        pos += 8;
        entries.push((name, off, size));
    }
    let data_start = pos;
    let mut best: Option<&[u8]> = None;
    for (name, off, size) in entries {
        if !name.ends_with(".tex") {
            continue;
        }
        let Some(blob) = pkg.get(data_start + off..data_start + off + size) else {
            continue;
        };
        if let Some(p) = blob.windows(8).position(|w| w == b"\x89PNG\r\n\x1a\n") {
            let slice = &blob[p..];
            if best.is_none_or(|b| slice.len() > b.len()) {
                best = Some(slice);
            }
        } else if let Some(p) = blob.windows(3).position(|w| w == b"\xff\xd8\xff") {
            let slice = &blob[p..];
            if best.is_none_or(|b| slice.len() > b.len()) {
                best = Some(slice);
            }
        }
    }
    best
}

/// Applies a static image (`preview.jpg` / `.png`) as the Windows desktop wallpaper (Fill mode).
pub fn set_static_wallpaper(img_path: &Path) -> Result<(), String> {
    if !img_path.is_file() {
        return Err("Preview image not found.".into());
    }
    let _ = write_hkcu_sz(r"Control Panel\Desktop", "WallpaperStyle", "10");
    let _ = write_hkcu_sz(r"Control Panel\Desktop", "TileWallpaper", "0");
    let w = wide(&img_path.to_string_lossy());
    let ok = unsafe { SystemParametersInfoW(SPI_SETDESKWALLPAPER, 0, w.as_ptr() as _, SPIF_UPDATEINIFILE | SPIF_SENDCHANGE) } != 0;
    if ok {
        Ok(())
    } else {
        Err("SystemParametersInfoW failed to set wallpaper.".into())
    }
}

pub fn set_wallpaper_autostart(enable: bool) -> Result<(), String> {
    if enable {
        let Some(engine) = find_wallpaper_engine() else {
            return Err("rs-wallpaper.exe not found.".into());
        };
        write_hkcu_sz(RUN_KEY, "WinnYuukWallpaper", &format!("\"{}\"", engine.display()))
    } else {
        let _ = Command::new("reg")
            .args(["delete", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run", "/v", "WinnYuukWallpaper", "/f"])
            .creation_flags(NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        Ok(())
    }
}

/// Desktop Shell icon targets (`This PC`, `Recycle Bin`, `User Files`, `Network`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DesktopIconTarget {
    ThisPc,
    RecycleBin,
    UserFiles,
    Network,
}

impl DesktopIconTarget {
    pub fn clsid(self) -> &'static str {
        match self {
            DesktopIconTarget::ThisPc => "{20D04FE0-3AEA-1069-A2D8-08002B30309D}",
            DesktopIconTarget::RecycleBin => "{645FF040-5081-101B-9F08-00AA002F954E}",
            DesktopIconTarget::UserFiles => "{59031A47-3F72-44A7-89C5-5595FE6B30EE}",
            DesktopIconTarget::Network => "{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            DesktopIconTarget::ThisPc => "This PC",
            DesktopIconTarget::RecycleBin => "Recycle Bin",
            DesktopIconTarget::UserFiles => "User Files",
            DesktopIconTarget::Network => "Network",
        }
    }
}

pub fn set_desktop_icon(target: DesktopIconTarget, ico_path: &Path) -> Result<(), String> {
    let key = format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\CLSID\{}\DefaultIcon", target.clsid());
    let val = format!("{},0", ico_path.display());
    write_hkcu_sz(&key, "", &val)?;
    if target == DesktopIconTarget::RecycleBin {
        write_hkcu_sz(&key, "empty", &val)?;
        write_hkcu_sz(&key, "full", &val)?;
    }
    refresh_shell_icons();
    Ok(())
}

pub fn restore_desktop_icons() {
    for t in [
        DesktopIconTarget::ThisPc,
        DesktopIconTarget::RecycleBin,
        DesktopIconTarget::UserFiles,
        DesktopIconTarget::Network,
    ] {
        let key = wide(&format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\CLSID\{}\DefaultIcon", t.clsid()));
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, key.as_ptr()) };
    }
    refresh_shell_icons();
}

/// Applies a custom `.ico` to a folder via `desktop.ini` and refreshes Explorer.
pub fn set_folder_icon(folder: &Path, ico_path: &Path) -> Result<(), String> {
    if !folder.is_dir() {
        return Err("Target folder does not exist.".into());
    }
    let ini_path = folder.join("desktop.ini");
    let content = format_desktop_ini(ico_path);
    let _ = unsafe { SetFileAttributesW(wide(&ini_path.to_string_lossy()).as_ptr(), 0x80) }; // FILE_ATTRIBUTE_NORMAL
    fs::write(&ini_path, content).map_err(|e| e.to_string())?;
    unsafe {
        SetFileAttributesW(wide(&ini_path.to_string_lossy()).as_ptr(), FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM);
        SetFileAttributesW(wide(&folder.to_string_lossy()).as_ptr(), FILE_ATTRIBUTE_READONLY);
    }
    refresh_shell_icons();
    Ok(())
}

pub fn format_desktop_ini(ico_path: &Path) -> String {
    format!("[.ShellClassInfo]\r\nIconResource={},0\r\n", ico_path.display())
}

pub fn refresh_shell_icons() {
    unsafe {
        SHChangeNotify(SHCNE_ASSOCCHANGED as i32, SHCNF_IDLIST | SHCNF_FLUSH, null(), null());
        // SPI_SETICONS (0x0058): forces Windows Explorer desktop to reload CLSID DefaultIcon (Recycle Bin, This PC, etc.).
        SystemParametersInfoW(0x0058, 0, null_mut(), SPIF_SENDCHANGE);
    }
    let _ = Command::new("ie4uinit.exe")
        .args(["-ClearIconCache"])
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = Command::new("ie4uinit.exe")
        .args(["-show"])
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    // Refresh Desktop view (WM_COMMAND 0x7103 = Refresh) so Recycle Bin / This PC updates immediately.
    unsafe {
        let progman = wide("Progman");
        let defview = wide("SHELLDLL_DefView");
        let p = FindWindowW(progman.as_ptr(), null());
        if !p.is_null() {
            let dv = FindWindowExW(p, null_mut(), defview.as_ptr(), null());
            if !dv.is_null() {
                PostMessageW(dv, WM_COMMAND, 0x7103, 0);
            }
        }
    }
}

// ---------- Windows Beautifier ----------

#[derive(Clone, Copy, Debug)]
pub struct BeautifyState {
    pub dark_mode: bool,
    pub transparency: bool,
    pub taskbar_center: bool,
    pub show_desktop_icons: bool,
}

pub fn read_beautify_state() -> BeautifyState {
    BeautifyState {
        dark_mode: read_hkcu_dword(PERSONALIZE_KEY, "AppsUseLightTheme").unwrap_or(0) == 0,
        transparency: read_hkcu_dword(PERSONALIZE_KEY, "EnableTransparency").unwrap_or(1) != 0,
        taskbar_center: read_hkcu_dword(EXPLORER_ADV_KEY, "TaskbarAl").unwrap_or(1) != 0,
        show_desktop_icons: read_hkcu_dword(EXPLORER_ADV_KEY, "HideIcons").unwrap_or(0) == 0,
    }
}

pub fn set_dark_mode(dark: bool) -> Result<(), String> {
    let val = u32::from(!dark);
    write_hkcu_dword(PERSONALIZE_KEY, "AppsUseLightTheme", val)?;
    write_hkcu_dword(PERSONALIZE_KEY, "SystemUsesLightTheme", val)?;
    broadcast_setting_change("ImmersiveColorSet");
    Ok(())
}

pub fn set_transparency(on: bool) -> Result<(), String> {
    write_hkcu_dword(PERSONALIZE_KEY, "EnableTransparency", u32::from(on))?;
    broadcast_setting_change("ImmersiveColorSet");
    Ok(())
}

pub fn set_taskbar_center(center: bool) -> Result<(), String> {
    write_hkcu_dword(EXPLORER_ADV_KEY, "TaskbarAl", u32::from(center))?;
    broadcast_setting_change("TraySettings");
    Ok(())
}

pub fn set_desktop_icons_visible(show: bool) -> Result<(), String> {
    write_hkcu_dword(EXPLORER_ADV_KEY, "HideIcons", u32::from(!show))?;
    refresh_shell_icons();
    Ok(())
}

fn broadcast_setting_change(area: &str) {
    let w = wide(area);
    unsafe {
        SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, 0, w.as_ptr() as _, SMTO_ABORTIFHUNG, 500, null_mut());
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn read_hkcu_dword(subkey: &str, name: &str) -> Option<u32> {
    let mut h = null_mut();
    let sk = wide(subkey);
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, sk.as_ptr(), 0, KEY_QUERY_VALUE, &mut h) } != 0 {
        return None;
    }
    let vn = wide(name);
    let mut val = 0u32;
    let mut len = size_of::<u32>() as u32;
    let ok = unsafe { RegGetValueW(h, null(), vn.as_ptr(), RRF_RT_REG_DWORD, null_mut(), (&mut val as *mut u32).cast(), &mut len) } == 0;
    unsafe { RegCloseKey(h) };
    ok.then_some(val)
}

fn write_hkcu_dword(subkey: &str, name: &str, val: u32) -> Result<(), String> {
    let mut h = null_mut();
    let sk = wide(subkey);
    let rc = unsafe { RegCreateKeyW(HKEY_CURRENT_USER, sk.as_ptr(), &mut h) };
    if rc != 0 {
        return Err(format!("Registry error {rc}"));
    }
    let vn = wide(name);
    let rc2 = unsafe { RegSetValueExW(h, vn.as_ptr(), 0, REG_DWORD, (&val as *const u32).cast(), 4) };
    unsafe { RegCloseKey(h) };
    if rc2 == 0 { Ok(()) } else { Err(format!("RegSetValueExW error {rc2}")) }
}

fn write_hkcu_sz(subkey: &str, name: &str, val: &str) -> Result<(), String> {
    let mut h = null_mut();
    let sk = wide(subkey);
    let rc = unsafe { RegCreateKeyW(HKEY_CURRENT_USER, sk.as_ptr(), &mut h) };
    if rc != 0 {
        return Err(format!("Registry error {rc}"));
    }
    let vn = wide(name);
    let wv = wide(val);
    let rc2 = unsafe { RegSetValueExW(h, vn.as_ptr(), 0, REG_SZ, wv.as_ptr().cast(), (wv.len() * 2) as u32) };
    unsafe { RegCloseKey(h) };
    if rc2 == 0 { Ok(()) } else { Err(format!("RegSetValueExW error {rc2}")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_config_round_trips() {
        let cfg = LiveWallpaperCfg {
            volume: 35,
            speed: 125,
            fit: true,
            pause_fullscreen: false,
            video: r"G:\Videos\cyber.mp4".into(),
        };
        let txt = cfg.serialize();
        assert_eq!(LiveWallpaperCfg::parse(&txt), cfg);
    }

    #[test]
    fn formats_desktop_ini_cleanly() {
        let s = format_desktop_ini(Path::new(r"G:\icons\folder.ico"));
        assert!(s.contains("[.ShellClassInfo]"));
        assert!(s.contains(r"IconResource=G:\icons\folder.ico,0"));
    }

    #[test]
    fn clsid_targets_are_valid_guids() {
        assert!(DesktopIconTarget::ThisPc.clsid().starts_with('{'));
        assert!(DesktopIconTarget::RecycleBin.clsid().ends_with('}'));
    }

    #[test]
    fn parses_wallpaper_engine_project_json() {
        let sample = "{\n\t\"file\" : \"739459_3840x2160.mp4\",\n\t\"general\" : { \"properties\" : { \"schemecolor\" : { \"type\" : \"color\", \"value\" : \"0.1 0.2 0.3\" } } },\n\t\"preview\" : \"preview.gif\",\n\t\"title\" : \"Alya Fashion edit\",\n\t\"type\" : \"video\"\n}";
        assert_eq!(json_str_field(sample, "title").as_deref(), Some("Alya Fashion edit"));
        assert_eq!(json_str_field(sample, "type").as_deref(), Some("video"));
        assert_eq!(json_str_field(sample, "file").as_deref(), Some("739459_3840x2160.mp4"));
    }

    #[test]
    fn extracts_embedded_png_from_pkgv() {
        let mut pkg = Vec::new();
        pkg.extend_from_slice(&8u32.to_le_bytes());
        pkg.extend_from_slice(b"PKGV0021");
        pkg.extend_from_slice(&1u32.to_le_bytes());
        let name = b"materials/bg.tex";
        pkg.extend_from_slice(&(name.len() as u32).to_le_bytes());
        pkg.extend_from_slice(name);
        let mut tex = vec![0u8; 16];
        tex.extend_from_slice(b"\x89PNG\r\n\x1a\nDATA");
        pkg.extend_from_slice(&0u32.to_le_bytes());
        pkg.extend_from_slice(&(tex.len() as u32).to_le_bytes());
        pkg.extend_from_slice(&tex);
        let out = parse_pkg_largest_image(&pkg).unwrap();
        assert!(out.starts_with(b"\x89PNG\r\n\x1a\n"));
    }
}
