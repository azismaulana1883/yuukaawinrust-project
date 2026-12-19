//! Smart Drive Optimizer (TRIM for SSD/NVMe, Defrag for HDD) + System Cleanup (DNS flush, DISM WinSxS).
use std::{
    ffi::c_void,
    os::windows::process::CommandExt,
    process::{Command, Stdio},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, GENERIC_READ, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, GetDiskFreeSpaceExW, GetLogicalDrives, OPEN_EXISTING},
    System::{
        IO::DeviceIoControl,
        Ioctl::{IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, STORAGE_PROPERTY_QUERY, StorageDeviceSeekPenaltyProperty},
    },
};

const NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MediaKind {
    SsdOrNvme,
    Hdd,
    Unknown,
}

impl MediaKind {
    pub fn label(self) -> &'static str {
        match self {
            MediaKind::SsdOrNvme => "SSD / NVMe (TRIM)",
            MediaKind::Hdd => "HDD (Defrag)",
            MediaKind::Unknown => "Drive (Optimize)",
        }
    }
}

#[derive(Clone, Debug)]
pub struct DriveOptEntry {
    pub letter: char,
    pub kind: MediaKind,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub status: String,
}

#[repr(C)]
struct DeviceSeekPenaltyDescriptor {
    version: u32,
    size: u32,
    incurs_seek_penalty: u8,
}

/// Detects fixed drives (C..Z) and whether each incurs seek penalty (HDD) or not (SSD/NVMe).
pub fn list_drives() -> Vec<DriveOptEntry> {
    let mask = unsafe { GetLogicalDrives() };
    let mut out = vec![];
    for i in 0..26u32 {
        if (mask & (1 << i)) == 0 {
            continue;
        }
        let letter = (b'A' + i as u8) as char;
        let root: Vec<u16> = format!("{letter}:\\").encode_utf16().chain(Some(0)).collect();
        let dtype = unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(root.as_ptr()) };
        if dtype != 3 {
            // 3 = DRIVE_FIXED
            continue;
        }
        let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
        unsafe { GetDiskFreeSpaceExW(root.as_ptr(), &mut avail, &mut total, &mut free) };
        let kind = detect_media_kind(letter);
        out.push(DriveOptEntry {
            letter,
            kind,
            total_bytes: total,
            free_bytes: free,
            status: "Ready".into(),
        });
    }
    out
}

fn detect_media_kind(letter: char) -> MediaKind {
    let path: Vec<u16> = format!(r"\\.\{letter}:").encode_utf16().chain(Some(0)).collect();
    unsafe {
        let h = CreateFileW(path.as_ptr(), GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut());
        if h.is_null() || h == INVALID_HANDLE_VALUE {
            return MediaKind::Unknown;
        }
        let query = STORAGE_PROPERTY_QUERY {
            PropertyId: StorageDeviceSeekPenaltyProperty,
            QueryType: PropertyStandardQuery,
            AdditionalParameters: [0],
        };
        let mut desc = DeviceSeekPenaltyDescriptor { version: 0, size: 0, incurs_seek_penalty: 0 };
        let mut ret = 0u32;
        let ok = DeviceIoControl(
            h,
            IOCTL_STORAGE_QUERY_PROPERTY,
            (&query as *const STORAGE_PROPERTY_QUERY).cast(),
            size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            (&mut desc as *mut DeviceSeekPenaltyDescriptor).cast::<c_void>(),
            size_of::<DeviceSeekPenaltyDescriptor>() as u32,
            &mut ret,
            std::ptr::null_mut(),
        ) != 0;
        CloseHandle(h);
        if !ok {
            MediaKind::Unknown
        } else if desc.incurs_seek_penalty == 0 {
            MediaKind::SsdOrNvme
        } else {
            MediaKind::Hdd
        }
    }
}

/// Runs TRIM (`/L`) on SSD/NVMe or Defrag+Consolidate (`/O`) on HDD via Windows `defrag.exe`.
pub fn optimize_drive(letter: char, kind: MediaKind) -> String {
    let drive = format!("{letter}:");
    let flag = match kind {
        MediaKind::SsdOrNvme => "/L",
        MediaKind::Hdd | MediaKind::Unknown => "/O",
    };
    let out = Command::new("defrag.exe")
        .args([&drive, flag, "/U"])
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .output();
    match out {
        Ok(o) if o.status.success() => {
            if kind == MediaKind::SsdOrNvme {
                format!("{drive} TRIM complete")
            } else {
                format!("{drive} Defrag/Optimize complete")
            }
        }
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr);
            let msg = err.lines().next().unwrap_or("Requires Administrator");
            format!("{drive}: {msg}")
        }
        Err(e) => format!("{drive}: {e}"),
    }
}

/// Flushes DNS cache and runs DISM WinSxS component cleanup (old Windows Update files).
pub fn deep_system_optimize() -> String {
    let dns_ok = Command::new("ipconfig")
        .args(["/flushdns"])
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());

    let dism = Command::new("Dism.exe")
        .args(["/Online", "/Cleanup-Image", "/StartComponentCleanup"])
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .output();

    let dism_msg = match dism {
        Ok(o) if o.status.success() => "DISM WinSxS cleanup OK",
        Ok(_) => "DISM skipped (run as Administrator for WinSxS cleanup)",
        Err(_) => "DISM unavailable",
    };
    format!("DNS Flush: {} | {dism_msg}", if dns_ok { "OK" } else { "Failed" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_at_least_one_fixed_drive() {
        let drives = list_drives();
        assert!(!drives.is_empty());
    }
}
