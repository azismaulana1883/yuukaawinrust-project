//! Thermal-safe USB disk scanning, GPT dual-partition formatting (FAT32 Boot + NTFS Data),
//! rate-limited chunk copy, and CNG SHA-256 verification.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::null_mut;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_ALG_HANDLE, BCRYPT_HASH_HANDLE, BCRYPT_SHA256_ALGORITHM, BCryptCloseAlgorithmProvider,
    BCryptCreateHash, BCryptDestroyHash, BCryptFinishHash, BCryptHashData, BCryptOpenAlgorithmProvider,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CHUNK_BYTES: usize = 4 * 1024 * 1024;
pub const FAT32_MAX_FILE_BYTES: u64 = 4_294_967_295; // 4 GiB - 1

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FormatMode {
    DualFat32PlusNtfs, // 32 GB FAT32 Boot + remainder NTFS Data/Games
    SingleFat32,       // Single FAT32 <= 32 GB bootable
    CopyVerifyOnly,    // Preserve existing partitions, overwrite/resume files + SHA-256 check
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SpeedMode {
    Adem,     // ~10 MB/s + 256 MB rest (recommended for NVMe/SATA USB enclosures)
    Seimbang, // ~25 MB/s + 512 MB rest
    Cepat,    // Full speed buffered copy
}

#[derive(Clone)]
pub struct UsbDisk {
    pub number: u32,
    pub model: String,
    pub size_bytes: u64,
    pub part_style: String,
    pub drive_letters: String,
}

#[derive(Clone)]
pub struct CopyProgress {
    pub pct: u32,
    pub copied_mb: u64,
    pub total_mb: u64,
    pub current_file: String,
    pub phase: String,
}

pub fn format_size_gb(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
}

/// Computes target throttle delay parameters `(chunk_pause_ms, rest_every_bytes, rest_pause_ms)`.
pub fn speed_profile_params(speed: SpeedMode) -> (u64, u64, u64) {
    match speed {
        SpeedMode::Adem => (120, 256 * 1024 * 1024, 3_000),
        SpeedMode::Seimbang => (40, 512 * 1024 * 1024, 1_500),
        SpeedMode::Cepat => (0, u64::MAX, 0),
    }
}

/// Parses `USB|Number|FriendlyName|Size|PartitionStyle|Letters|BusType` lines, keeping USB non-system disks only.
pub fn parse_usb_disks(raw: &str) -> Vec<UsbDisk> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let cols: Vec<&str> = line.split('|').map(str::trim).collect();
        if cols.first().copied() != Some("USB") || cols.len() < 7 {
            continue;
        }
        let Ok(number) = cols[1].parse::<u32>() else { continue };
        let bus_type = cols[6].to_string();
        if !bus_type.eq_ignore_ascii_case("USB") {
            continue;
        }
        out.push(UsbDisk {
            number,
            model: if cols[2].is_empty() { format!("USB Disk #{number}") } else { cols[2].to_string() },
            size_bytes: cols[3].parse::<u64>().unwrap_or(0),
            part_style: cols[4].to_string(),
            drive_letters: cols[5].to_string(),
        });
    }
    out
}

/// Generates clean `diskpart` commands for GPT UEFI formatting without touching non-USB disks.
pub fn build_diskpart_script(disk_num: u32, size_bytes: u64, mode: FormatMode) -> Result<String, String> {
    let size_mb = size_bytes / (1024 * 1024);
    match mode {
        FormatMode::DualFat32PlusNtfs => {
            if size_mb < 10_000 {
                return Err("Dual FAT32+NTFS mode needs >= 10 GB USB drive; use Single FAT32 instead.".into());
            }
            let boot_mb = (size_mb - 1024).min(32_768);
            Ok(format!(
                "select disk {disk_num}\r\n\
                 clean\r\n\
                 convert gpt\r\n\
                 create partition primary size={boot_mb}\r\n\
                 format fs=fat32 quick label=\"WIN11_YUUKAA\"\r\n\
                 assign\r\n\
                 create partition primary\r\n\
                 format fs=ntfs quick label=\"YUUKAA_DATA\"\r\n\
                 assign\r\n\
                 exit\r\n"
            ))
        }
        FormatMode::SingleFat32 => {
            if size_mb > 32_768 {
                Ok(format!(
                    "select disk {disk_num}\r\n\
                     clean\r\n\
                     convert gpt\r\n\
                     create partition primary size=32768\r\n\
                     format fs=fat32 quick label=\"WIN11_YUUKAA\"\r\n\
                     assign\r\n\
                     exit\r\n"
                ))
            } else {
                Ok(format!(
                    "select disk {disk_num}\r\n\
                     clean\r\n\
                     convert gpt\r\n\
                     create partition primary\r\n\
                     format fs=fat32 quick label=\"WIN11_YUUKAA\"\r\n\
                     assign\r\n\
                     exit\r\n"
                ))
            }
        }
        FormatMode::CopyVerifyOnly => Err("No diskpart script needed in Copy/Verify mode.".into()),
    }
}

/// Validates that no file exceeds 4 GiB - 1 when copying to a FAT32 partition.
pub fn validate_fat32_files(files: &[(PathBuf, PathBuf, u64)]) -> Result<(), String> {
    for (src, _, len) in files {
        if *len > FAT32_MAX_FILE_BYTES {
            let gb = *len as f64 / (1024.0 * 1024.0 * 1024.0);
            return Err(format!(
                "File '{}' ({:.2} GiB) exceeds 4 GiB FAT32 limit! Rebuild ISO with split install.swm (Opsi A).",
                src.display(),
                gb
            ));
        }
    }
    Ok(())
}

fn run_ps(script: &str) -> Result<String, String> {
    let out = Command::new("powershell")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("powershell: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !out.status.success() {
        return Err(if stderr.is_empty() { stdout } else { stderr });
    }
    Ok(stdout)
}

/// Lists only non-system USB disks (`BusType == 'USB'`).
pub fn scan_usb_disks() -> Result<Vec<UsbDisk>, String> {
    let ps = r#"
$ErrorActionPreference = 'SilentlyContinue'
Get-Disk | Where-Object { $_.BusType -eq 'USB' -and -not $_.IsSystem -and -not $_.IsBoot } | ForEach-Object {
    $n = $_.Number
    $lets = (Get-Partition -DiskNumber $n | Where-Object { $_.DriveLetter } | ForEach-Object { "$($_.DriveLetter):" }) -join ', '
    $m = ($_.FriendlyName -replace '\|',' ')
    Write-Output ("USB|{0}|{1}|{2}|{3}|{4}|{5}" -f $n, $m.Trim(), $_.Size, $_.PartitionStyle, $lets, $_.BusType)
}
"#;
    let raw = run_ps(ps)?;
    Ok(parse_usb_disks(&raw))
}

fn assert_disk_still_usb_and_non_system(disk_num: u32) -> Result<(), String> {
    let ps = format!(
        r#"
$d = Get-Disk -Number {disk_num} -ErrorAction Stop
if ($d.BusType -ne 'USB' -or $d.IsSystem -or $d.IsBoot) {{
    throw "SAFETY ABORT: Disk {disk_num} is NOT a non-system USB drive ($($d.BusType))."
}}
Write-Output "OK"
"#
    );
    let out = run_ps(&ps)?;
    if out.contains("OK") {
        Ok(())
    } else {
        Err(format!("Safety verification failed for Disk {disk_num}."))
    }
}

fn find_usb_fat32_target_letter(disk_num: u32) -> Result<String, String> {
    let ps = format!(
        r#"
Start-Sleep -Milliseconds 1200
$parts = Get-Partition -DiskNumber {disk_num} -ErrorAction Stop | Where-Object {{ $_.DriveLetter }}
$fat = $null
foreach ($p in $parts) {{
    $v = Get-Volume -Partition $p -ErrorAction SilentlyContinue
    if ($v -and $v.FileSystem -eq 'FAT32') {{ $fat = "$($v.DriveLetter):\"; break }}
}}
if (-not $fat -and $parts.Count -gt 0) {{ $fat = "$($parts[0].DriveLetter):\" }}
if (-not $fat) {{ throw "No drive letter assigned to FAT32 boot partition on Disk {disk_num}." }}
Write-Output $fat
"#
    );
    let letter = run_ps(&ps)?;
    if letter.trim().is_empty() {
        Err(format!("Could not locate assigned drive letter on Disk {disk_num}."))
    } else {
        Ok(letter.trim().to_string())
    }
}

fn mount_iso_drive(iso_path: &Path) -> Result<String, String> {
    let escaped = iso_path.to_string_lossy().replace('\'', "''");
    let ps = format!(
        r#"
$ErrorActionPreference = 'Stop'
$img = Mount-DiskImage -ImagePath '{escaped}' -PassThru
Start-Sleep -Milliseconds 500
$vol = $img | Get-Volume | Select-Object -First 1
if (-not $vol -or -not $vol.DriveLetter) {{ throw 'Mounted ISO has no drive letter.' }}
Write-Output "$($vol.DriveLetter):\"
"#
    );
    let out = run_ps(&ps)?;
    Ok(out.lines().last().unwrap_or("").trim().to_string())
}

fn dismount_iso_drive(iso_path: &Path) {
    let escaped = iso_path.to_string_lossy().replace('\'', "''");
    let _ = run_ps(&format!("Dismount-DiskImage -ImagePath '{escaped}' -ErrorAction SilentlyContinue | Out-Null"));
}

struct IsoMountGuard {
    path: PathBuf,
}

impl Drop for IsoMountGuard {
    fn drop(&mut self) {
        dismount_iso_drive(&self.path);
    }
}

fn collect_iso_files(src_root: &Path, cur: &Path, dst_root: &Path, out: &mut Vec<(PathBuf, PathBuf, u64)>) -> Result<(), String> {
    let rd = fs::read_dir(cur).map_err(|e| format!("read {}: {e}", cur.display()))?;
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_iso_files(src_root, &p, dst_root, out)?;
        } else {
            let rel = p.strip_prefix(src_root).map_err(|e| format!("strip_prefix: {e}"))?;
            let dst = dst_root.join(rel);
            let sz = fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
            out.push((p, dst, sz));
        }
    }
    Ok(())
}

/// Computes SHA-256 via Windows CNG (`bcrypt.dll`) in 1 MB chunks without excessive RAM.
pub fn file_sha256(path: &Path) -> Result<String, String> {
    let mut f = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut alg: BCRYPT_ALG_HANDLE = null_mut();
    let mut hash: BCRYPT_HASH_HANDLE = null_mut();
    unsafe {
        if BCryptOpenAlgorithmProvider(&mut alg, BCRYPT_SHA256_ALGORITHM, null_mut(), 0) != 0 {
            return Err("BCryptOpenAlgorithmProvider failed".into());
        }
        let rc = BCryptCreateHash(alg, &mut hash, null_mut(), 0, null_mut(), 0, 0);
        if rc != 0 {
            BCryptCloseAlgorithmProvider(alg, 0);
            return Err("BCryptCreateHash failed".into());
        }
    }

    let mut buf = vec![0u8; 1024 * 1024];
    let res = (|| -> Result<String, String> {
        loop {
            let n = f.read(&mut buf).map_err(|e| format!("read {}: {e}", path.display()))?;
            if n == 0 {
                break;
            }
            let rc = unsafe { BCryptHashData(hash, buf.as_ptr().cast_mut(), n as u32, 0) };
            if rc != 0 {
                return Err("BCryptHashData failed".into());
            }
        }
        let mut digest = [0u8; 32];
        let rc = unsafe { BCryptFinishHash(hash, digest.as_mut_ptr(), 32, 0) };
        if rc != 0 {
            return Err("BCryptFinishHash failed".into());
        }
        Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
    })();

    unsafe {
        BCryptDestroyHash(hash);
        BCryptCloseAlgorithmProvider(alg, 0);
    }
    res
}

fn copy_file_throttled<F>(
    src: &Path,
    dst: &Path,
    len: u64,
    speed: SpeedMode,
    cancel: &AtomicBool,
    bytes_since_rest: &mut u64,
    total_copied: &mut u64,
    total_all: u64,
    on_prog: &mut F,
) -> Result<(), String>
where
    F: FnMut(CopyProgress),
{
    if cancel.load(Ordering::SeqCst) {
        return Err("Cancelled by user.".into());
    }
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
    }
    let rel_name = dst.file_name().unwrap_or_default().to_string_lossy().to_string();

    if speed == SpeedMode::Cepat || len <= (CHUNK_BYTES as u64) {
        fs::copy(src, dst).map_err(|e| format!("copy {}: {e}", src.display()))?;
        *total_copied += len;
        *bytes_since_rest += len;
        let pct = ((*total_copied * 100) / total_all.max(1)).min(99) as u32;
        on_prog(CopyProgress {
            pct,
            copied_mb: *total_copied / (1024 * 1024),
            total_mb: total_all / (1024 * 1024),
            current_file: rel_name,
            phase: "Copying ISO payload...".into(),
        });
        return Ok(());
    }

    let (chunk_sleep_ms, rest_every, rest_pause_ms) = speed_profile_params(speed);
    let mut reader = File::open(src).map_err(|e| format!("open {}: {e}", src.display()))?;
    let mut writer = File::create(dst).map_err(|e| format!("create {}: {e}", dst.display()))?;
    let mut buf = vec![0u8; CHUNK_BYTES];
    let mut last_ui = Instant::now();

    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err("Cancelled by user.".into());
        }
        let n = reader.read(&mut buf).map_err(|e| format!("read {}: {e}", src.display()))?;
        if n == 0 {
            break;
        }
        writer.write_all(&buf[..n]).map_err(|e| format!("write {}: {e}", dst.display()))?;
        *total_copied += n as u64;
        *bytes_since_rest += n as u64;

        if *bytes_since_rest >= rest_every {
            let _ = writer.sync_data();
            *bytes_since_rest = 0;
            on_prog(CopyProgress {
                pct: ((*total_copied * 100) / total_all.max(1)).min(99) as u32,
                copied_mb: *total_copied / (1024 * 1024),
                total_mb: total_all / (1024 * 1024),
                current_file: rel_name.clone(),
                phase: format!("Thermal cooldown pause ({:.1}s)...", rest_pause_ms as f64 / 1000.0),
            });
            thread::sleep(Duration::from_millis(rest_pause_ms));
        } else if chunk_sleep_ms > 0 {
            thread::sleep(Duration::from_millis(chunk_sleep_ms));
        }

        if last_ui.elapsed() >= Duration::from_millis(250) {
            last_ui = Instant::now();
            let pct = ((*total_copied * 100) / total_all.max(1)).min(99) as u32;
            on_prog(CopyProgress {
                pct,
                copied_mb: *total_copied / (1024 * 1024),
                total_mb: total_all / (1024 * 1024),
                current_file: rel_name.clone(),
                phase: "Writing cool throttled chunks...".into(),
            });
        }
    }
    let _ = writer.sync_data();
    Ok(())
}

/// Runs complete format (unless `CopyVerifyOnly`), cool throttled copy, and SHA-256 verification.
pub fn write_iso_to_usb<F>(
    iso_path: &Path,
    disk: &UsbDisk,
    mode: FormatMode,
    speed: SpeedMode,
    cancel: Arc<AtomicBool>,
    mut on_prog: F,
) -> Result<String, String>
where
    F: FnMut(CopyProgress),
{
    if !iso_path.is_file() {
        return Err(format!("ISO file not found: {}", iso_path.display()));
    }
    assert_disk_still_usb_and_non_system(disk.number)?;

    if mode != FormatMode::CopyVerifyOnly {
        on_prog(CopyProgress {
            pct: 1,
            copied_mb: 0,
            total_mb: 0,
            current_file: disk.model.clone(),
            phase: "Formatting USB partitions cleanly via diskpart...".into(),
        });
        let dp_script = build_diskpart_script(disk.number, disk.size_bytes, mode)?;
        let dp_file = std::env::temp_dir().join(format!("yuukaa_dp_{}.txt", std::process::id()));
        fs::write(&dp_file, dp_script).map_err(|e| format!("write diskpart script: {e}"))?;
        let out = Command::new("diskpart")
            .args(["/s", &dp_file.to_string_lossy()])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("diskpart: {e}"))?;
        let _ = fs::remove_file(&dp_file);
        if !out.status.success() {
            let msg = String::from_utf8_lossy(&out.stdout);
            return Err(format!("diskpart failed: {}", msg.trim()));
        }
    }

    let target_root_str = find_usb_fat32_target_letter(disk.number)?;
    let target_root = PathBuf::from(&target_root_str);
    on_prog(CopyProgress {
        pct: 2,
        copied_mb: 0,
        total_mb: 0,
        current_file: iso_path.file_name().unwrap_or_default().to_string_lossy().to_string(),
        phase: "Mounting source ISO image...".into(),
    });
    let src_root_str = mount_iso_drive(iso_path)?;
    let _guard = IsoMountGuard { path: iso_path.to_path_buf() };
    let src_root = PathBuf::from(&src_root_str);

    let mut files = Vec::new();
    collect_iso_files(&src_root, &src_root, &target_root, &mut files)?;
    if files.is_empty() {
        return Err("Mounted ISO appears empty.".into());
    }

    let fs_is_fat32 = mode != FormatMode::CopyVerifyOnly || {
        let letter = target_root_str.chars().next().unwrap_or('H');
        run_ps(&format!("(Get-Volume -DriveLetter '{letter}').FileSystem"))
            .map(|s| s.eq_ignore_ascii_case("FAT32"))
            .unwrap_or(true)
    };
    if fs_is_fat32 {
        validate_fat32_files(&files)?;
    }

    let total_all: u64 = files.iter().map(|f| f.2).sum();
    let mut total_copied: u64 = 0;
    let mut bytes_since_rest: u64 = 0;
    let mut copied_cnt = 0usize;
    let mut skipped_cnt = 0usize;

    for (src, dst, len) in &files {
        if cancel.load(Ordering::SeqCst) {
            return Err("Cancelled by user.".into());
        }
        // In Resume/CopyVerifyOnly mode, skip non-critical files that already match exact size
        let skip_existing = mode == FormatMode::CopyVerifyOnly
            && dst.is_file()
            && fs::metadata(dst).map(|m| m.len()).ok() == Some(*len)
            && !dst.file_name().unwrap_or_default().to_string_lossy().eq_ignore_ascii_case("autounattend.xml");
        if skip_existing {
            total_copied += *len;
            skipped_cnt += 1;
            continue;
        }
        copy_file_throttled(
            src,
            dst,
            *len,
            speed,
            &cancel,
            &mut bytes_since_rest,
            &mut total_copied,
            total_all,
            &mut on_prog,
        )?;
        copied_cnt += 1;
    }

    // SHA-256 verify critical boot & install image payloads
    on_prog(CopyProgress {
        pct: 99,
        copied_mb: total_all / (1024 * 1024),
        total_mb: total_all / (1024 * 1024),
        current_file: "SHA-256 verification".into(),
        phase: "Verifying SHA-256 integrity on critical USB files...".into(),
    });
    let mut verified_cnt = 0usize;
    for (src, dst, _) in &files {
        let low = src.to_string_lossy().to_ascii_lowercase();
        let is_critical = low.ends_with(".swm")
            || low.ends_with("\\install.esd")
            || low.ends_with("\\install.wim")
            || low.ends_with("\\bootmgfw.efi")
            || low.ends_with("\\bootx64.efi")
            || low.ends_with("\\autounattend.xml");
        if is_critical {
            let h1 = file_sha256(src)?;
            let h2 = file_sha256(dst)?;
            if h1 != h2 {
                return Err(format!(
                    "SHA-256 mismatch on {}! Retry using 'Copy / Verify Only' + 'Adem' speed.",
                    dst.display()
                ));
            }
            verified_cnt += 1;
        }
    }

    on_prog(CopyProgress {
        pct: 100,
        copied_mb: total_all / (1024 * 1024),
        total_mb: total_all / (1024 * 1024),
        current_file: format!("Done ({target_root_str})"),
        phase: "Completed cleanly!".into(),
    });

    let extra = if mode == FormatMode::DualFat32PlusNtfs {
        " | Second NTFS partition ready for AyoDance/games!"
    } else {
        ""
    };
    Ok(format!(
        "DONE on {target_root_str}: {copied_cnt} copied ({skipped_cnt} unchanged), {verified_cnt} critical files SHA-256 VERIFIED{extra}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_only_non_system_usb_disks() {
        let raw = "\
USB|3|ADATA SX6000PNP|256060514304|GPT|H:|USB
USB|4|Internal NVMe|1000204886016|GPT|C:|NVMe
";
        let list = parse_usb_disks(raw);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].number, 3);
        assert_eq!(list[0].model, "ADATA SX6000PNP");
    }

    #[test]
    fn generates_gpt_dual_and_single_fat32_diskpart_scripts() {
        let dual = build_diskpart_script(3, 256 * 1024 * 1024 * 1024, FormatMode::DualFat32PlusNtfs).unwrap();
        assert!(dual.contains("select disk 3"));
        assert!(dual.contains("create partition primary size=32768"));
        assert!(dual.contains("format fs=fat32 quick"));
        assert!(dual.contains("format fs=ntfs quick"));

        let single = build_diskpart_script(2, 16 * 1024 * 1024 * 1024, FormatMode::SingleFat32).unwrap();
        assert!(single.contains("format fs=fat32 quick"));
        assert!(!single.contains("ntfs"));
    }

    #[test]
    fn guards_fat32_4gb_file_limit() {
        let ok_list = vec![(PathBuf::from("install.swm"), PathBuf::from("H:\\install.swm"), 3_800 * 1024 * 1024)];
        assert!(validate_fat32_files(&ok_list).is_ok());
        let bad_list = vec![(PathBuf::from("install.esd"), PathBuf::from("H:\\install.esd"), 5_500_000_000)];
        assert!(validate_fat32_files(&bad_list).is_err());
    }
}
