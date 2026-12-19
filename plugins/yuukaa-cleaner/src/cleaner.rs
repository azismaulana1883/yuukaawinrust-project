//! Safe CCleaner-style junk analyzer, cleaner, and folder size analyzer.
use std::{
    env, fs,
    path::{Path, PathBuf},
};

/// A cleanable category shown in the Analyze & Clean view.
#[derive(Clone, Debug)]
pub struct CleanCategory {
    pub id: &'static str,
    pub name: &'static str,
    pub detail: &'static str,
    pub checked: bool,
    pub files: u64,
    pub bytes: u64,
    pub paths: Vec<PathBuf>,
    pub is_recycle_bin: bool,
}

/// Summary returned after running `clean_selected`.
#[derive(Clone, Copy, Debug, Default)]
pub struct CleanReport {
    pub deleted_files: u64,
    pub freed_bytes: u64,
    pub skipped_locked: u64,
}

/// Top-level entry returned by the folder disk analyzer.
#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct FolderEntry {
    pub name: String,
    pub bytes: u64,
    pub files: u64,
    pub is_dir: bool,
}

/// Safe cleanable item discovered by Smart Drive Analyzer on a chosen partition.
#[derive(Clone, Debug)]
pub struct SmartJunkItem {
    pub path: PathBuf,
    pub reason: &'static str,
    pub bytes: u64,
    pub checked: bool,
    pub is_dir: bool,
}

/// Live progress snapshot emitted during Smart Drive Analyzer scan.
#[derive(Clone, Debug)]
pub struct SmartProgress {
    pub current_folder: String,
    pub scanned_dirs: usize,
    pub total_top_dirs: usize,
    pub done_top_dirs: usize,
    pub items: Vec<SmartJunkItem>,
}

/// Formats a byte count into human-readable units (B, KB, MB, GB).
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

/// Builds the default safe category list for the current Windows user.
pub fn default_categories() -> Vec<CleanCategory> {
    let local = env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let win_dir = env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));

    let mut user_temp = vec![];
    if let Some(t) = env::var_os("TEMP").map(PathBuf::from) {
        user_temp.push(t);
    }

    let mut browser_caches = vec![];
    if let Some(ref l) = local {
        for sub in [
            r"Google\Chrome\User Data\Default\Cache",
            r"Google\Chrome\User Data\Default\Code Cache",
            r"Google\Chrome\User Data\Default\GPUCache",
            r"Microsoft\Edge\User Data\Default\Cache",
            r"Microsoft\Edge\User Data\Default\Code Cache",
            r"Microsoft\Edge\User Data\Default\GPUCache",
            r"BraveSoftware\Brave-Browser\User Data\Default\Cache",
            r"BraveSoftware\Brave-Browser\User Data\Default\Code Cache",
        ] {
            let p = l.join(sub);
            if p.is_dir() {
                browser_caches.push(p);
            }
        }
        let ff = l.join(r"Mozilla\Firefox\Profiles");
        if let Ok(entries) = fs::read_dir(ff) {
            for e in entries.flatten() {
                let c = e.path().join("cache2");
                if c.is_dir() {
                    browser_caches.push(c);
                }
            }
        }
    }

    let crash_dumps = local.as_ref().map(|l| vec![l.join("CrashDumps")]).unwrap_or_default();
    let thumbs = local
        .as_ref()
        .map(|l| vec![l.join(r"Microsoft\Windows\Explorer")])
        .unwrap_or_default();
    let d3d_cache = local.as_ref().map(|l| vec![l.join("D3DSCache")]).unwrap_or_default();

    let prog_data = env::var_os("ProgramData").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    let sys_drive = env::var_os("SystemDrive").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:"));
    let mut nv_cache = vec![];
    if let Some(ref l) = local {
        nv_cache.push(l.join(r"NVIDIA\DXCache"));
        nv_cache.push(l.join(r"NVIDIA\GLCache"));
    }
    nv_cache.push(prog_data.join(r"NVIDIA Corporation\Downloader"));

    vec![
        CleanCategory {
            id: "user_temp",
            name: "User Temporary Files",
            detail: "%TEMP% scratch files",
            checked: true,
            files: 0,
            bytes: 0,
            paths: user_temp,
            is_recycle_bin: false,
        },
        CleanCategory {
            id: "win_temp",
            name: "Windows Temp & Logs",
            detail: "C:\\Windows\\Temp (elevated for full access)",
            checked: true,
            files: 0,
            bytes: 0,
            paths: vec![win_dir.join("Temp")],
            is_recycle_bin: false,
        },
        CleanCategory {
            id: "browser_cache",
            name: "Browser Caches",
            detail: "Chrome, Edge, Brave, Firefox cache only (keeps logins)",
            checked: true,
            files: 0,
            bytes: 0,
            paths: browser_caches,
            is_recycle_bin: false,
        },
        CleanCategory {
            id: "nv_installers",
            name: "NVIDIA Unpacked Drivers & Downloader Cache",
            detail: "C:\\NVIDIA, ProgramData\\NVIDIA\\Downloader, DX/GL Shader Cache",
            checked: true,
            files: 0,
            bytes: 0,
            paths: [vec![sys_drive.join("NVIDIA")], nv_cache].concat(),
            is_recycle_bin: false,
        },
        CleanCategory {
            id: "nv_installer2",
            name: "NVIDIA Old Installer2 Package Cache",
            detail: "C:\\Program Files\\NVIDIA Corporation\\Installer2 (optional)",
            checked: false,
            files: 0,
            bytes: 0,
            paths: vec![sys_drive.join(r"Program Files\NVIDIA Corporation\Installer2")],
            is_recycle_bin: false,
        },
        CleanCategory {
            id: "d3d_cache",
            name: "DirectX Shader Cache",
            detail: "%LOCALAPPDATA%\\D3DSCache",
            checked: true,
            files: 0,
            bytes: 0,
            paths: d3d_cache,
            is_recycle_bin: false,
        },
        CleanCategory {
            id: "crash_dumps",
            name: "Crash Dumps",
            detail: "%LOCALAPPDATA%\\CrashDumps",
            checked: true,
            files: 0,
            bytes: 0,
            paths: crash_dumps,
            is_recycle_bin: false,
        },
        CleanCategory {
            id: "wu_cache",
            name: "Windows Update Download Cache",
            detail: "SoftwareDistribution\\Download (finished update installers)",
            checked: false,
            files: 0,
            bytes: 0,
            paths: vec![win_dir.join(r"SoftwareDistribution\Download")],
            is_recycle_bin: false,
        },
        CleanCategory {
            id: "win_old",
            name: "Windows Upgrade Leftovers (Windows.old / ~BT)",
            detail: "Old Windows upgrade installers (irreversible)",
            checked: false,
            files: 0,
            bytes: 0,
            paths: vec![sys_drive.join("Windows.old"), sys_drive.join("$Windows.~BT"), sys_drive.join("$Windows.~WS")],
            is_recycle_bin: false,
        },
        CleanCategory {
            id: "thumb_cache",
            name: "Thumbnail Cache",
            detail: "thumbcache_*.db in Explorer cache",
            checked: false,
            files: 0,
            bytes: 0,
            paths: thumbs,
            is_recycle_bin: false,
        },
        CleanCategory {
            id: "recycle_bin",
            name: "Recycle Bin",
            detail: "Empty Windows Recycle Bin",
            checked: false,
            files: 0,
            bytes: 0,
            paths: vec![],
            is_recycle_bin: true,
        },
    ]
}

/// Scans all categories without deleting anything.
pub fn analyze_categories(cats: &mut [CleanCategory]) {
    for cat in cats.iter_mut() {
        cat.files = 0;
        cat.bytes = 0;
        if cat.is_recycle_bin {
            let (f, b) = query_recycle_bin();
            cat.files = f;
            cat.bytes = b;
            continue;
        }
        for p in &cat.paths {
            if !p.exists() {
                continue;
            }
            if cat.id == "thumb_cache" {
                let (f, b) = scan_matching_files(p, "thumbcache_", ".db");
                cat.files += f;
                cat.bytes += b;
            } else {
                let (f, b) = dir_size(p);
                cat.files += f;
                cat.bytes += b;
            }
        }
    }
}

/// Deletes files inside checked categories, skipping locked files gracefully.
pub fn clean_selected(cats: &mut [CleanCategory]) -> CleanReport {
    let mut report = CleanReport::default();
    for cat in cats.iter_mut() {
        if !cat.checked {
            continue;
        }
        if cat.is_recycle_bin {
            if empty_recycle_bin() {
                report.deleted_files += cat.files;
                report.freed_bytes += cat.bytes;
                cat.files = 0;
                cat.bytes = 0;
            }
            continue;
        }
        for p in &cat.paths {
            if !p.exists() || !is_safe_clean_target(p) {
                continue;
            }
            if cat.id == "thumb_cache" {
                clean_matching_files(p, "thumbcache_", ".db", &mut report);
            } else {
                clean_dir_contents(p, &mut report, false);
            }
        }
        // Re-scan remaining size for accurate post-clean status.
        let mut rem_f = 0;
        let mut rem_b = 0;
        for p in &cat.paths {
            if cat.id == "thumb_cache" {
                let (f, b) = scan_matching_files(p, "thumbcache_", ".db");
                rem_f += f;
                rem_b += b;
            } else {
                let (f, b) = dir_size(p);
                rem_f += f;
                rem_b += b;
            }
        }
        cat.files = rem_f;
        cat.bytes = rem_b;
    }
    report
}

/// Analyzes immediate children of `root` sorted by largest size first.
#[allow(dead_code)]
pub fn analyze_folder(root: &Path) -> Vec<FolderEntry> {
    let mut out = vec![];
    let Ok(entries) = fs::read_dir(root) else {
        return out;
    };
    for e in entries.flatten() {
        let path = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        let Ok(meta) = e.metadata() else {
            continue;
        };
        if meta.is_dir() {
            let (files, bytes) = dir_size(&path);
            out.push(FolderEntry { name, bytes, files, is_dir: true });
        } else {
            out.push(FolderEntry { name, bytes: meta.len(), files: 1, is_dir: false });
        }
    }
    out.sort_by(|a, b| b.bytes.cmp(&a.bytes));
    out
}

/// Returns true for OS/system directories that Smart Analyzer must never delete from.
pub fn is_protected_os_dir(path: &Path) -> bool {
    let s = path.to_string_lossy().to_ascii_lowercase();
    let name = path.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if matches!(name.as_str(), "system volume information" | "$recycle.bin" | "recovery" | "winsxs" | "system32" | "syswow64" | "boot" | ".git") {
        return true;
    }
    s.contains(r"\windows\system")
        || s.contains(r"\windows\winsxs")
        || s.contains(r"\windows\servicing")
        || s.contains(r"\program files\windowsapps")
        || s.ends_with(r":\program files")
        || s.ends_with(r":\program files (x86)")
}

fn classify_safe_dir(name_lower: &str) -> Option<&'static str> {
    match name_lower {
        "temp" | "tmp" => Some("Temp folder"),
        "crashdumps" => Some("Crash dumps"),
        "d3dscache" | "gpucache" | "code cache" | "shadercache" => Some("Shader / GPU cache"),
        "cache2" => Some("Browser cache"),
        _ => None,
    }
}

fn classify_safe_file(name_lower: &str) -> Option<&'static str> {
    if name_lower.ends_with(".tmp") || name_lower.ends_with(".temp") {
        Some("Temporary file (.tmp)")
    } else if name_lower.ends_with(".dmp") || name_lower.ends_with(".mdmp") || name_lower.ends_with(".hdmp") {
        Some("Crash dump (.dmp)")
    } else if name_lower.ends_with(".log") {
        Some("Log file (.log)")
    } else if name_lower.ends_with(".bak") || name_lower.ends_with(".old") {
        Some("Backup / old file")
    } else if name_lower == "thumbs.db" {
        Some("Thumbnail DB")
    } else {
        None
    }
}

/// Scans a drive partition (e.g. `C`, `D`, `E`, `F`, `G`) for safe-to-delete junk, streaming progress.
pub fn smart_analyze_drive<F>(letter: char, mut on_progress: F)
where
    F: FnMut(SmartProgress),
{
    let root = PathBuf::from(format!("{letter}:\\"));
    smart_analyze_root(&root, &mut on_progress);
}

pub fn smart_analyze_root<F>(root: &Path, on_progress: &mut F)
where
    F: FnMut(SmartProgress),
{
    let mut top_dirs = vec![];
    let mut found: Vec<SmartJunkItem> = vec![];

    if let Ok(entries) = fs::read_dir(root) {
        for e in entries.flatten() {
            let p = e.path();
            let Ok(ft) = e.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                if !is_protected_os_dir(&p) {
                    top_dirs.push(p);
                }
            } else if ft.is_file() {
                let name = e.file_name().to_string_lossy().to_ascii_lowercase();
                if let Some(reason) = classify_safe_file(&name) {
                    let bytes = e.metadata().map(|m| m.len()).unwrap_or(0);
                    if bytes > 0 {
                        found.push(SmartJunkItem { path: p, reason, bytes, checked: true, is_dir: false });
                    }
                }
            }
        }
    }

    let total_top = top_dirs.len().max(1);
    let mut scanned_dirs = 0usize;

    for (idx, top) in top_dirs.iter().enumerate() {
        let top_name = top.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| top.display().to_string());
        let mut stack = vec![top.clone()];
        while let Some(dir) = stack.pop() {
            scanned_dirs += 1;
            if scanned_dirs.is_multiple_of(80) {
                let mut snap = found.clone();
                snap.sort_by(|a, b| b.bytes.cmp(&a.bytes));
                snap.truncate(300);
                on_progress(SmartProgress {
                    current_folder: dir.display().to_string(),
                    scanned_dirs,
                    total_top_dirs: total_top,
                    done_top_dirs: idx,
                    items: snap,
                });
            }
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for e in entries.flatten() {
                let Ok(ft) = e.file_type() else {
                    continue;
                };
                if ft.is_symlink() {
                    continue;
                }
                let p = e.path();
                let name_lower = e.file_name().to_string_lossy().to_ascii_lowercase();
                if ft.is_dir() {
                    if is_protected_os_dir(&p) {
                        continue;
                    }
                    if let Some(reason) = classify_safe_dir(&name_lower) {
                        let (_, bytes) = dir_size(&p);
                        if bytes > 4096 {
                            found.push(SmartJunkItem { path: p, reason, bytes, checked: true, is_dir: true });
                        }
                    } else {
                        stack.push(p);
                    }
                } else if ft.is_file()
                    && let Some(reason) = classify_safe_file(&name_lower)
                {
                    let bytes = e.metadata().map(|m| m.len()).unwrap_or(0);
                    if bytes > 0 {
                        found.push(SmartJunkItem { path: p, reason, bytes, checked: true, is_dir: false });
                    }
                }
            }
        }

        let mut snap = found.clone();
        snap.sort_by(|a, b| b.bytes.cmp(&a.bytes));
        snap.truncate(300);
        on_progress(SmartProgress {
            current_folder: top_name,
            scanned_dirs,
            total_top_dirs: total_top,
            done_top_dirs: idx + 1,
            items: snap,
        });
    }

    found.sort_by(|a, b| b.bytes.cmp(&a.bytes));
    found.truncate(300);
    on_progress(SmartProgress {
        current_folder: "Complete".into(),
        scanned_dirs,
        total_top_dirs: total_top,
        done_top_dirs: total_top,
        items: found,
    });
}

/// Deletes checked items found by Smart Drive Analyzer.
pub fn clean_smart_items(items: &mut Vec<SmartJunkItem>) -> CleanReport {
    let mut report = CleanReport::default();
    let mut remaining = Vec::with_capacity(items.len());
    for item in items.drain(..) {
        if !item.checked || !is_safe_clean_target(&item.path) {
            remaining.push(item);
            continue;
        }
        if item.is_dir {
            clean_dir_contents(&item.path, &mut report, false);
        } else if fs::remove_file(&item.path).is_ok() {
            report.deleted_files += 1;
            report.freed_bytes += item.bytes;
        } else {
            report.skipped_locked += 1;
            remaining.push(item);
        }
    }
    *items = remaining;
    report
}

/// Guards against accidentally cleaning drive roots or top-level system directories.
pub fn is_safe_clean_target(path: &Path) -> bool {
    let s = path.to_string_lossy().to_lowercase();
    let trimmed = s.trim_end_matches(['\\', '/']);
    if trimmed.len() <= 3 {
        return false;
    }
    !matches!(
        trimmed,
        r"c:\windows" | r"c:\windows\system32" | r"c:\users" | r"c:\program files" | r"c:\program files (x86)"
    )
}

fn dir_size(root: &Path) -> (u64, u64) {
    let mut files = 0u64;
    let mut bytes = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let Ok(ft) = e.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                stack.push(e.path());
            } else if ft.is_file() {
                files += 1;
                bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
            }
        }
    }
    (files, bytes)
}

fn scan_matching_files(dir: &Path, prefix: &str, suffix: &str) -> (u64, u64) {
    let mut files = 0;
    let mut bytes = 0;
    let Ok(entries) = fs::read_dir(dir) else {
        return (0, 0);
    };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_lowercase();
        if name.starts_with(prefix) && name.ends_with(suffix) && e.file_type().is_ok_and(|t| t.is_file()) {
            files += 1;
            bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
        }
    }
    (files, bytes)
}

fn clean_matching_files(dir: &Path, prefix: &str, suffix: &str, report: &mut CleanReport) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_lowercase();
        if name.starts_with(prefix) && name.ends_with(suffix) && e.file_type().is_ok_and(|t| t.is_file()) {
            let len = e.metadata().map(|m| m.len()).unwrap_or(0);
            if fs::remove_file(e.path()).is_ok() {
                report.deleted_files += 1;
                report.freed_bytes += len;
            } else {
                report.skipped_locked += 1;
            }
        }
    }
}

fn clean_dir_contents(dir: &Path, report: &mut CleanReport, remove_self: bool) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let Ok(ft) = e.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let p = e.path();
        if ft.is_dir() {
            clean_dir_contents(&p, report, true);
        } else if ft.is_file() {
            let len = e.metadata().map(|m| m.len()).unwrap_or(0);
            if fs::remove_file(&p).is_ok() {
                report.deleted_files += 1;
                report.freed_bytes += len;
            } else {
                report.skipped_locked += 1;
            }
        }
    }
    if remove_self {
        let _ = fs::remove_dir(dir);
    }
}

fn query_recycle_bin() -> (u64, u64) {
    use windows_sys::Win32::UI::Shell::{SHQUERYRBINFO, SHQueryRecycleBinW};
    let mut info: SHQUERYRBINFO = unsafe { std::mem::zeroed() };
    info.cbSize = size_of::<SHQUERYRBINFO>() as u32;
    let hr = unsafe { SHQueryRecycleBinW(std::ptr::null(), &mut info) };
    if hr >= 0 {
        (info.i64NumItems.max(0) as u64, info.i64Size.max(0) as u64)
    } else {
        (0, 0)
    }
}

fn empty_recycle_bin() -> bool {
    use windows_sys::Win32::UI::Shell::{SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHERB_NOSOUND, SHEmptyRecycleBinW};
    let hr = unsafe { SHEmptyRecycleBinW(std::ptr::null_mut(), std::ptr::null(), SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND) };
    hr >= 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_formatting() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2 KB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(format_bytes(3 * 1024 * 1024 * 1024), "3.00 GB");
    }

    #[test]
    fn safety_guard_rejects_roots() {
        assert!(!is_safe_clean_target(Path::new(r"C:\")));
        assert!(!is_safe_clean_target(Path::new(r"C:\Windows")));
        assert!(!is_safe_clean_target(Path::new(r"C:\Windows\System32")));
        assert!(is_safe_clean_target(Path::new(r"C:\Windows\Temp")));
    }

    #[test]
    fn folder_analyzer_orders_by_size() {
        let base = env::temp_dir().join(format!("yuukaa_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("big_dir")).unwrap();
        fs::write(base.join("small.txt"), vec![1u8; 10]).unwrap();
        fs::write(base.join("big_dir").join("data.bin"), vec![2u8; 2000]).unwrap();

        let entries = analyze_folder(&base);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "big_dir");
        assert_eq!(entries[0].bytes, 2000);
        assert_eq!(entries[1].name, "small.txt");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn smart_analyzer_skips_protected_and_finds_junk() {
        assert!(is_protected_os_dir(Path::new(r"C:\Windows\System32")));
        assert!(is_protected_os_dir(Path::new(r"C:\Program Files")));
        assert!(!is_protected_os_dir(Path::new(r"D:\Games")));

        let base = env::temp_dir().join(format!("yuukaa_smart_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("App").join("Temp")).unwrap();
        fs::write(base.join("App").join("Temp").join("a.tmp"), vec![1u8; 8192]).unwrap();
        fs::write(base.join("crash.dmp"), vec![2u8; 4096]).unwrap();

        let mut last = None;
        smart_analyze_root(&base, &mut |p| last = Some(p));
        let res = last.unwrap();
        assert!(res.items.iter().any(|i| i.path.ends_with("crash.dmp")));
        assert!(res.items.iter().any(|i| i.path.ends_with("Temp")));

        let _ = fs::remove_dir_all(&base);
    }
}
