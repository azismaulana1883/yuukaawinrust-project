//! Game Boost HUD Overlay: anti-cheat-safe top-right overlay with ETW/RTSS FPS, CPU, RAM & GPU telemetry.
use std::{
    collections::VecDeque,
    ffi::c_void,
    ptr::{null, null_mut},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering},
    },
    thread::{self, JoinHandle},
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, COLORREF, FILETIME, FreeLibrary, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::*,
    System::{
        Diagnostics::Etw::*,
        LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW},
        Memory::{FILE_MAP_ALL_ACCESS, FILE_MAP_READ, MEMORY_BASIC_INFORMATION, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, VirtualQuery},
        Performance::*,
        Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW},
        Threading::{GetCurrentProcessId, GetSystemTimes},
    },
    UI::{
        HiDpi::GetDpiForWindow,
        WindowsAndMessaging::*,
    },
};

use crate::booster;

const SESSION_NAME: &str = "YuukaaCleanerFps";
// Microsoft-Windows-DxgKrnl {802EC45A-1E99-4B83-9920-87C98277BA9D}
const DXGKRNL_GUID: windows_sys::core::GUID = windows_sys::core::GUID::from_u128(0x802EC45A_1E99_4B83_9920_87C98277BA9D);
const DXGKRNL_PRESENT_EVENT_ID: u16 = 184;
const DXGKRNL_KEYWORD_BASE: u64 = 0x1;

const TIMER_HUD: usize = 1;
const HUD_REFRESH_MS: u32 = 500;
const RTSS_OWNER: &str = "YuukaaCleaner";
const RTSS_SIG: u32 = 0x5254_5353; // 'RTSS'
const MAHM_SIG: u32 = 0x4D41_484D; // 'MAHM'
const HWIS_SIG: u32 = 0x4857_6953; // 'HWiS'

const C_HUD_BG: COLORREF = 0x0013_100F;
const C_HUD_BORDER: COLORREF = 0x0042_352E;
const C_HUD_TEXT: COLORREF = 0x00F2_ECE9;
const C_HUD_MUTED: COLORREF = 0x009C_8E86;
const C_HUD_ACCENT: COLORREF = 0x00F6_823B;
const C_HUD_GREEN: COLORREF = 0x005E_C522;
const C_HUD_AMBER: COLORREF = 0x000B_9EF5;
const C_HUD_RED: COLORREF = 0x0044_44EF;

/// Snapshot of live telemetry rendered in the corner HUD & optionally RTSS OSD.
#[derive(Clone, Debug, Default)]
pub struct HudSnapshot {
    pub fps: Option<u32>,
    pub etw_denied: bool,
    pub rtss_active_fg: bool,
    pub cpu_name: String,
    pub cpu_pct: u32,
    pub cpu_temp_c: Option<u32>,
    pub ram_used_gb: u64,
    pub ram_total_gb: u64,
    pub gpu_name: String,
    pub gpu_pct: Option<u32>,
    pub gpu_temp_c: Option<u32>,
}

/// Pure helpers tested without Windows UI.
pub fn compact_cpu_name(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    for strip in [
        "13th Gen ", "14th Gen ", "12th Gen ", "11th Gen ", "10th Gen ",
        "Intel(R) Core(TM) ", "Intel(R) Xeon(R) ", "AMD ", " Processor",
    ] {
        s = s.replace(strip, "");
    }
    if let Some((head, _)) = s.split_once(" CPU @") {
        s = head.to_string();
    }
    if let Some((head, _)) = s.split_once(" with ") {
        s = head.to_string();
    }
    let words: Vec<&str> = s.split_whitespace().collect();
    if words.len() >= 2 && words.last().is_some_and(|w| w.ends_with("-Core")) {
        s = words[..words.len() - 1].join(" ");
    }
    let out = s.trim();
    if out.is_empty() { "CPU".into() } else { out.to_string() }
}

pub fn compact_gpu_name(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    for strip in [
        "NVIDIA GeForce ", "AMD Radeon(TM) ", "AMD Radeon ", "Intel(R) Arc(TM) ",
        "Intel(R) UHD ", "Intel(R) Iris(R) ", " Graphics",
    ] {
        s = s.replace(strip, "");
    }
    let out = s.trim();
    if out.is_empty() { "GPU".into() } else { out.to_string() }
}

/// Calculates rounded FPS from monotonic nanosecond frame timestamps within `window_ns`.
pub fn compute_fps(timestamps_ns: &[u64], now_ns: u64, window_ns: u64) -> Option<u32> {
    if timestamps_ns.len() < 2 || window_ns == 0 {
        return None;
    }
    let cutoff = now_ns.saturating_sub(window_ns);
    let idx = timestamps_ns.partition_point(|&t| t < cutoff);
    let recent = &timestamps_ns[idx..];
    if recent.len() < 2 {
        return None;
    }
    let span = recent.last()?.saturating_sub(*recent.first()?);
    if span < 20_000_000 {
        return None;
    }
    let fps = ((recent.len() - 1) as f64 * 1_000_000_000.0) / span as f64;
    Some(fps.round().clamp(1.0, 9999.0) as u32)
}

/// Formats the compact single-line HUD text (used for measurement & RTSS OSD output).
pub fn format_hud_line(snap: &HudSnapshot) -> String {
    let fps_part = match snap.fps {
        Some(f) => format!("FPS : {f}"),
        None if snap.etw_denied => "FPS : -- (Admin)".into(),
        None => "FPS : --".into(),
    };
    let cpu_part = match snap.cpu_temp_c {
        Some(t) => format!("{} : {}% {t}\u{00B0}C", snap.cpu_name, snap.cpu_pct),
        None => format!("{} : {}%", snap.cpu_name, snap.cpu_pct),
    };
    let ram_part = if snap.ram_total_gb > 0 {
        format!("RAM : {}/{} GB", snap.ram_used_gb, snap.ram_total_gb)
    } else {
        "RAM : --".into()
    };
    let gpu_load = match snap.gpu_pct {
        Some(p) => format!("{p}%"),
        None => "--%".into(),
    };
    let gpu_part = match snap.gpu_temp_c {
        Some(t) => format!("{} : {gpu_load}  Suhu GPU : {t}\u{00B0}C", snap.gpu_name),
        None => format!("{} : {gpu_load}", snap.gpu_name),
    };
    format!("{fps_part}  |  {cpu_part}  |  {ram_part}  |  {gpu_part}")
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn read_cpu_model() -> String {
    let sub = wide(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0");
    let val = wide("ProcessorNameString");
    let mut buf = [0u16; 128];
    let mut size = (buf.len() * 2) as u32;
    let rc = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, sub.as_ptr(), val.as_ptr(), RRF_RT_REG_SZ, null_mut(), buf.as_mut_ptr().cast(), &mut size) };
    if rc == 0 && size >= 2 {
        let len = (size as usize / 2).saturating_sub(1).min(buf.len());
        compact_cpu_name(&String::from_utf16_lossy(&buf[..len]))
    } else {
        "CPU".into()
    }
}

// ---------- NVML (NVIDIA no-admin telemetry) ----------

#[repr(C)]
struct NvmlUtilization {
    gpu: u32,
    memory: u32,
}

struct NvmlReader {
    lib: isize,
    device: usize,
    name: String,
    get_util: unsafe extern "C" fn(usize, *mut NvmlUtilization) -> i32,
    get_temp: unsafe extern "C" fn(usize, u32, *mut u32) -> i32,
    shutdown: Option<unsafe extern "C" fn() -> i32>,
}

impl NvmlReader {
    fn open() -> Option<Self> {
        unsafe {
            let mut lib = LoadLibraryW(wide("nvml.dll").as_ptr());
            if lib.is_null() {
                lib = LoadLibraryW(wide(r"C:\Program Files\NVIDIA Corporation\NVSMI\nvml.dll").as_ptr());
            }
            if lib.is_null() {
                return None;
            }
            let init = GetProcAddress(lib, c"nvmlInit_v2".as_ptr().cast());
            let by_idx = GetProcAddress(lib, c"nvmlDeviceGetHandleByIndex_v2".as_ptr().cast());
            let get_name = GetProcAddress(lib, c"nvmlDeviceGetName".as_ptr().cast());
            let get_util = GetProcAddress(lib, c"nvmlDeviceGetUtilizationRates".as_ptr().cast());
            let get_temp = GetProcAddress(lib, c"nvmlDeviceGetTemperature".as_ptr().cast());
            if init.is_none() || by_idx.is_none() || get_util.is_none() || get_temp.is_none() {
                FreeLibrary(lib);
                return None;
            }
            let init_fn: unsafe extern "C" fn() -> i32 = std::mem::transmute(init);
            if init_fn() != 0 {
                FreeLibrary(lib);
                return None;
            }
            let by_idx_fn: unsafe extern "C" fn(u32, *mut usize) -> i32 = std::mem::transmute(by_idx);
            let mut dev = 0usize;
            if by_idx_fn(0, &mut dev) != 0 {
                FreeLibrary(lib);
                return None;
            }
            let mut gpu_name = String::from("NVIDIA GPU");
            if let Some(gn) = get_name {
                let gn_fn: unsafe extern "C" fn(usize, *mut u8, u32) -> i32 = std::mem::transmute(gn);
                let mut buf = [0u8; 96];
                if gn_fn(dev, buf.as_mut_ptr(), buf.len() as u32) == 0 {
                    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                    gpu_name = compact_gpu_name(&String::from_utf8_lossy(&buf[..end]));
                }
            }
            let shutdown = GetProcAddress(lib, c"nvmlShutdown".as_ptr().cast()).map(|f| std::mem::transmute(f));
            Some(Self {
                lib: lib as isize,
                device: dev,
                name: gpu_name,
                get_util: std::mem::transmute(get_util),
                get_temp: std::mem::transmute(get_temp),
                shutdown,
            })
        }
    }

    fn read(&self) -> (Option<u32>, Option<u32>) {
        let mut util = NvmlUtilization { gpu: 0, memory: 0 };
        let pct = if unsafe { (self.get_util)(self.device, &mut util) } == 0 { Some(util.gpu.min(100)) } else { None };
        let mut t = 0u32;
        let temp = if unsafe { (self.get_temp)(self.device, 0, &mut t) } == 0 && (1..140).contains(&t) { Some(t) } else { None };
        (pct, temp)
    }
}

impl Drop for NvmlReader {
    fn drop(&mut self) {
        unsafe {
            if let Some(s) = self.shutdown {
                let _ = s();
            }
            if self.lib != 0 {
                FreeLibrary(self.lib as _);
            }
        }
    }
}

// ---------- Fallback GPU via DXGI + D3DKMT + PDH (AMD / Intel) ----------

#[repr(C)]
struct DxgiGuid(u32, u16, u16, [u8; 8]);
const IID_IDXGIFACTORY1: DxgiGuid = DxgiGuid(0x770aae78, 0xf26f, 0x4dba, [0xa8, 0x29, 0x25, 0x3c, 0x83, 0xd1, 0xb3, 0x87]);

#[link(name = "dxgi")]
unsafe extern "system" {
    fn CreateDXGIFactory1(riid: *const DxgiGuid, out: *mut *mut c_void) -> i32;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn D3DKMTOpenAdapterFromLuid(p: *mut D3dOpenFromLuid) -> i32;
    fn D3DKMTQueryAdapterInfo(p: *mut D3dQueryInfo) -> i32;
    fn D3DKMTCloseAdapter(p: *mut u32) -> i32;
}

#[repr(C)]
struct D3dOpenFromLuid {
    low: u32,
    high: i32,
    handle: u32,
}

#[repr(C)]
struct D3dQueryInfo {
    handle: u32,
    ty: u32,
    data: *mut c_void,
    size: u32,
}

fn dxgi_primary_adapter() -> Option<(String, (u32, i32))> {
    unsafe {
        let mut factory: *mut c_void = null_mut();
        if CreateDXGIFactory1(&IID_IDXGIFACTORY1, &mut factory) != 0 || factory.is_null() {
            return None;
        }
        let vtbl_f = *(factory as *const *const usize);
        let enum1: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32 = std::mem::transmute_copy(&*vtbl_f.add(12));
        let rel_f: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute_copy(&*vtbl_f.add(2));

        let mut found = None;
        let mut i = 0u32;
        loop {
            let mut ad: *mut c_void = null_mut();
            if enum1(factory, i, &mut ad) != 0 || ad.is_null() {
                break;
            }
            i += 1;
            let vtbl_a = *(ad as *const *const usize);
            let get_desc1: unsafe extern "system" fn(*mut c_void, *mut u8) -> i32 = std::mem::transmute_copy(&*vtbl_a.add(10));
            let rel_a: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute_copy(&*vtbl_a.add(2));
            let mut d = [0u8; 312];
            if get_desc1(ad, d.as_mut_ptr()) == 0 {
                let flags = u32::from_le_bytes([d[304], d[305], d[306], d[307]]);
                let w: Vec<u16> = d[..256].as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&c| c != 0).collect();
                let name = String::from_utf16_lossy(&w);
                if flags & 2 == 0 && !name.to_ascii_lowercase().contains("basic render") {
                    let luid = (
                        u32::from_le_bytes([d[296], d[297], d[298], d[299]]),
                        i32::from_le_bytes([d[300], d[301], d[302], d[303]]),
                    );
                    found = Some((compact_gpu_name(&name), luid));
                    rel_a(ad);
                    break;
                }
            }
            rel_a(ad);
        }
        rel_f(factory);
        found
    }
}

fn d3dkmt_gpu_temp(luid: (u32, i32)) -> Option<u32> {
    unsafe {
        let mut open = D3dOpenFromLuid { low: luid.0, high: luid.1, handle: 0 };
        if D3DKMTOpenAdapterFromLuid(&mut open) != 0 {
            return None;
        }
        let mut perf = [0u8; 64];
        let mut q = D3dQueryInfo { handle: open.handle, ty: 62, data: perf.as_mut_ptr().cast(), size: perf.len() as u32 };
        let ok = D3DKMTQueryAdapterInfo(&mut q) == 0;
        let mut h = open.handle;
        D3DKMTCloseAdapter(&mut h);
        if !ok {
            return None;
        }
        let t = u32::from_le_bytes([perf[56], perf[57], perf[58], perf[59]]);
        (t > 10 && t < 1400).then_some((t + 5) / 10)
    }
}

struct PdhGpuUsage {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
}

impl PdhGpuUsage {
    fn open() -> Option<Self> {
        unsafe {
            let mut query: PDH_HQUERY = null_mut();
            if PdhOpenQueryW(null(), 0, &mut query) != 0 {
                return None;
            }
            let mut counter: PDH_HCOUNTER = null_mut();
            let path = wide(r"\GPU Engine(*engtype_3D)\Utilization Percentage");
            if PdhAddEnglishCounterW(query, path.as_ptr(), 0, &mut counter) != 0 {
                PdhCloseQuery(query);
                return None;
            }
            PdhCollectQueryData(query);
            Some(Self { query, counter })
        }
    }

    fn read_pct(&self) -> Option<u32> {
        unsafe {
            if PdhCollectQueryData(self.query) != 0 {
                return None;
            }
            let (mut size, mut count) = (0u32, 0u32);
            let rc = PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut size, &mut count, null_mut());
            if rc != 0x8000_07D2 {
                return Some(0);
            }
            if size == 0 {
                return Some(0);
            }
            let mut buf = vec![0u64; size as usize / 8 + 8];
            let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
            if PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut size, &mut count, items) != 0 {
                return None;
            }
            let mut sum = 0.0f64;
            for i in 0..count as usize {
                let it = &*items.add(i);
                if it.FmtValue.CStatus == 0 {
                    sum += it.FmtValue.Anonymous.doubleValue;
                }
            }
            Some(sum.round().clamp(0.0, 100.0) as u32)
        }
    }
}

impl Drop for PdhGpuUsage {
    fn drop(&mut self) {
        unsafe { PdhCloseQuery(self.query) };
    }
}

// ---------- Shared Memory Integrations (RTSS, MSI Afterburner, HWiNFO) ----------

unsafe fn mapped_len(ptr: *const c_void) -> usize {
    let mut mbi: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { VirtualQuery(ptr, &mut mbi, size_of::<MEMORY_BASIC_INFORMATION>()) } == 0 {
        0
    } else {
        mbi.RegionSize
    }
}

unsafe fn read_u32_at(base: *const u8, off: usize, limit: usize) -> Option<u32> {
    if off.checked_add(4)? > limit {
        return None;
    }
    Some(unsafe { (base.add(off) as *const u32).read_unaligned() })
}

unsafe fn read_f32_at(base: *const u8, off: usize, limit: usize) -> Option<f32> {
    if off.checked_add(4)? > limit {
        return None;
    }
    Some(unsafe { (base.add(off) as *const f32).read_unaligned() })
}

fn cstr_prefix(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).trim().to_string()
}

/// Reads live game FPS from RTSSSharedMemoryV2 (if RTSS.exe is running), and updates/releases our OSD slot.
fn sync_rtss(fg_pid: u32, osd_text: Option<&str>) -> (Option<u32>, bool) {
    let access = if osd_text.is_some() { FILE_MAP_ALL_ACCESS } else { FILE_MAP_READ };
    let h = unsafe { OpenFileMappingW(access, 0, wide("RTSSSharedMemoryV2").as_ptr()) };
    if h.is_null() {
        return (None, false);
    }
    let view = unsafe { MapViewOfFile(h, access, 0, 0, 0) };
    if view.Value.is_null() {
        unsafe { CloseHandle(h) };
        return (None, false);
    }
    let limit = unsafe { mapped_len(view.Value) };
    let base = view.Value as *mut u8;
    let mut fps_out = None;
    let mut fg_active = false;

    unsafe {
        let sig = read_u32_at(base, 0, limit).unwrap_or(0);
        let ver = read_u32_at(base, 4, limit).unwrap_or(0);
        if sig == RTSS_SIG && ver >= 0x0002_0000 {
            let app_entry_sz = read_u32_at(base, 8, limit).unwrap_or(0) as usize;
            let app_off = read_u32_at(base, 12, limit).unwrap_or(0) as usize;
            let app_cnt = read_u32_at(base, 16, limit).unwrap_or(0) as usize;
            let osd_entry_sz = read_u32_at(base, 20, limit).unwrap_or(0) as usize;
            let osd_off = read_u32_at(base, 24, limit).unwrap_or(0) as usize;
            let osd_cnt = read_u32_at(base, 28, limit).unwrap_or(0) as usize;

            let now_tick = windows_sys::Win32::System::SystemInformation::GetTickCount();
            if app_entry_sz >= 284 && app_off > 0 {
                let last_fg_idx = if ver >= 0x0002_0010 { read_u32_at(base, 64, limit) } else { None };
                let mut best: Option<(u32, bool)> = None;
                for i in 0..app_cnt.min(256) {
                    let entry = app_off.saturating_add(i * app_entry_sz);
                    if entry.saturating_add(app_entry_sz) > limit {
                        break;
                    }
                    let pid = read_u32_at(base, entry, limit).unwrap_or(0);
                    let flags = read_u32_at(base, entry + 264, limit).unwrap_or(0);
                    let t0 = read_u32_at(base, entry + 268, limit).unwrap_or(0);
                    let t1 = read_u32_at(base, entry + 272, limit).unwrap_or(0);
                    let frames = read_u32_at(base, entry + 276, limit).unwrap_or(0);
                    let frame_us = read_u32_at(base, entry + 280, limit).unwrap_or(0);
                    let is_fg = pid != 0 && (pid == fg_pid || last_fg_idx == Some(i as u32));
                    let fresh = flags != 0 && t1 > 0 && now_tick.wrapping_sub(t1) < 2500;
                    if is_fg && fresh {
                        let fps = if t1 > t0 && frames > 0 {
                            ((1000.0 * frames as f64) / (t1 - t0) as f64).round() as u32
                        } else if frame_us > 0 {
                            (1_000_000.0 / frame_us as f64).round() as u32
                        } else {
                            0
                        };
                        if fps > 0 {
                            best = Some((fps.min(9999), pid == fg_pid));
                            if pid == fg_pid {
                                break;
                            }
                        }
                    }
                }
                if let Some((f, exact_fg)) = best {
                    fps_out = Some(f);
                    fg_active = exact_fg;
                }
            }

            // Update or clear our OSD slot (>= 1 so slot 0 remains reserved for MSI Afterburner).
            if osd_entry_sz >= 512 && osd_off > 0 && osd_cnt > 1 {
                let mut wrote = false;
                if let Some(txt) = osd_text {
                    let formatted = if ver >= 0x0002_000b { format!("<P2>{txt}") } else { txt.to_string() };
                    for pass in 0..2 {
                        for idx in 1..osd_cnt.min(16) {
                            let entry = osd_off.saturating_add(idx * osd_entry_sz);
                            if entry.saturating_add(osd_entry_sz) > limit {
                                break;
                            }
                            let owner_slice = std::slice::from_raw_parts_mut(base.add(entry + 256), 256);
                            let owner = cstr_prefix(owner_slice);
                            if pass == 1 && owner.is_empty() {
                                let ob = RTSS_OWNER.as_bytes();
                                let n = ob.len().min(255);
                                owner_slice.fill(0);
                                owner_slice[..n].copy_from_slice(&ob[..n]);
                            }
                            if cstr_prefix(owner_slice) == RTSS_OWNER {
                                let busy_ok = if ver >= 0x0002_000e && limit >= 40 {
                                    let busy = &*(base.add(36) as *const AtomicI32);
                                    (busy.fetch_or(1, Ordering::AcqRel) & 1) == 0
                                } else {
                                    true
                                };
                                if busy_ok {
                                    let payload: Vec<u8> = formatted
                                        .chars()
                                        .map(|c| match c {
                                            '\u{00B0}' => 0xB0,
                                            c if c.is_ascii() => c as u8,
                                            _ => b'?',
                                        })
                                        .collect();
                                    if ver >= 0x0002_0007 && osd_entry_sz >= 512 + 4096 {
                                        let slot = std::slice::from_raw_parts_mut(base.add(entry + 512), 4096);
                                        let n = payload.len().min(4095);
                                        slot.fill(0);
                                        slot[..n].copy_from_slice(&payload[..n]);
                                    } else {
                                        let slot = std::slice::from_raw_parts_mut(base.add(entry), 256);
                                        let n = payload.len().min(255);
                                        slot.fill(0);
                                        slot[..n].copy_from_slice(&payload[..n]);
                                    }
                                    if ver >= 0x0002_000e && limit >= 40 {
                                        let busy = &*(base.add(36) as *const AtomicI32);
                                        busy.store(0, Ordering::Release);
                                    }
                                    let frame = &*(base.add(32) as *const AtomicU32);
                                    frame.fetch_add(1, Ordering::AcqRel);
                                }
                                wrote = true;
                                break;
                            }
                        }
                        if wrote {
                            break;
                        }
                    }
                } else {
                    for idx in 1..osd_cnt.min(16) {
                        let entry = osd_off.saturating_add(idx * osd_entry_sz);
                        if entry.saturating_add(osd_entry_sz) > limit {
                            break;
                        }
                        let owner_slice = std::slice::from_raw_parts(base.add(entry + 256), 256);
                        if cstr_prefix(owner_slice) == RTSS_OWNER {
                            std::ptr::write_bytes(base.add(entry), 0, osd_entry_sz);
                            let frame = &*(base.add(32) as *const AtomicU32);
                            frame.fetch_add(1, Ordering::AcqRel);
                        }
                    }
                }
            }
        }
        UnmapViewOfFile(view);
        CloseHandle(h);
    }
    (fps_out, fg_active)
}

#[derive(Default)]
struct SharedTemps {
    cpu_temp_c: Option<u32>,
    gpu_temp_c: Option<u32>,
    gpu_pct: Option<u32>,
}

/// Reads optional CPU temperature (and GPU fallback) from MSI Afterburner `MAHMSharedMemory` if running.
fn read_mahm_sensors() -> SharedTemps {
    let mut out = SharedTemps::default();
    let h = unsafe { OpenFileMappingW(FILE_MAP_READ, 0, wide("MAHMSharedMemory").as_ptr()) };
    if h.is_null() {
        return out;
    }
    let view = unsafe { MapViewOfFile(h, FILE_MAP_READ, 0, 0, 0) };
    if !view.Value.is_null() {
        let limit = unsafe { mapped_len(view.Value) };
        let base = view.Value as *const u8;
        unsafe {
            let sig = read_u32_at(base, 0, limit).unwrap_or(0);
            let ver = read_u32_at(base, 4, limit).unwrap_or(0);
            if sig == MAHM_SIG && ver >= 0x0002_0000 {
                let hdr_sz = read_u32_at(base, 8, limit).unwrap_or(0) as usize;
                let count = read_u32_at(base, 12, limit).unwrap_or(0) as usize;
                let entry_sz = read_u32_at(base, 16, limit).unwrap_or(0) as usize;
                if entry_sz >= 1324 && hdr_sz >= 28 {
                    for i in 0..count.min(256) {
                        let off = hdr_sz + i * entry_sz;
                        if off + entry_sz > limit {
                            break;
                        }
                        let val = read_f32_at(base, off + 1300, limit).unwrap_or(f32::MAX);
                        let src_id = read_u32_at(base, off + 1320, limit).unwrap_or(u32::MAX);
                        if !val.is_finite() || val > 1000.0 {
                            continue;
                        }
                        match src_id {
                            0x0000_0080 if (1.0..=125.0).contains(&val) => out.cpu_temp_c = Some(val.round() as u32),
                            0x0000_0000 if (1.0..=130.0).contains(&val) => out.gpu_temp_c = Some(val.round() as u32),
                            0x0000_0030 if (0.0..=100.0).contains(&val) => out.gpu_pct = Some(val.round() as u32),
                            _ => {}
                        }
                    }
                }
            }
            UnmapViewOfFile(view);
        }
    }
    unsafe { CloseHandle(h) };
    out
}

/// Reads optional CPU package temperature from HWiNFO `Global\HWiNFO_SENS_SM2` if running.
fn read_hwinfo_cpu_temp() -> Option<u32> {
    let h = unsafe { OpenFileMappingW(FILE_MAP_READ, 0, wide(r"Global\HWiNFO_SENS_SM2").as_ptr()) };
    if h.is_null() {
        return None;
    }
    let view = unsafe { MapViewOfFile(h, FILE_MAP_READ, 0, 0, 0) };
    let mut best = None;
    if !view.Value.is_null() {
        let limit = unsafe { mapped_len(view.Value) };
        let base = view.Value as *const u8;
        unsafe {
            let sig = read_u32_at(base, 0, limit).unwrap_or(0);
            if sig == HWIS_SIG && limit >= 44 {
                let r_off = read_u32_at(base, 32, limit).unwrap_or(0) as usize;
                let r_sz = read_u32_at(base, 36, limit).unwrap_or(0) as usize;
                let r_cnt = read_u32_at(base, 40, limit).unwrap_or(0) as usize;
                if r_sz >= 292 && r_off > 0 {
                    for i in 0..r_cnt.min(1024) {
                        let e = r_off + i * r_sz;
                        if e + r_sz > limit {
                            break;
                        }
                        let ty = read_u32_at(base, e, limit).unwrap_or(0);
                        if ty != 1 {
                            continue; // SENSOR_TYPE_TEMP
                        }
                        let label = cstr_prefix(std::slice::from_raw_parts(base.add(e + 12), 128)).to_ascii_lowercase();
                        if label.contains("cpu") || label.contains("package") || label.contains("tctl") {
                            let val = (base.add(e + 284) as *const f64).read_unaligned();
                            if (1.0..=125.0).contains(&val) {
                                best = Some(val.round() as u32);
                                if label.contains("package") || label.contains("tctl") {
                                    break;
                                }
                            }
                        }
                    }
                }
            }
            UnmapViewOfFile(view);
        }
    }
    unsafe { CloseHandle(h) };
    best
}

// ---------- ETW Kernel Present Listener (Anti-Cheat Safe FPS) ----------

#[repr(C)]
struct TraceProps {
    props: EVENT_TRACE_PROPERTIES,
    name: [u16; 64],
}

impl TraceProps {
    fn new() -> Self {
        let mut p: Self = unsafe { std::mem::zeroed() };
        p.props.Wnode.BufferSize = size_of::<Self>() as u32;
        p.props.Wnode.Flags = WNODE_FLAG_TRACED_GUID;
        p.props.Wnode.ClientContext = 1; // QPC timestamps
        p.props.LogFileMode = EVENT_TRACE_REAL_TIME_MODE;
        p.props.BufferSize = 64;
        p.props.MinimumBuffers = 4;
        p.props.MaximumBuffers = 16;
        p.props.FlushTimer = 1;
        p.props.LoggerNameOffset = std::mem::offset_of!(Self, name) as u32;
        p
    }
}

struct EtwFpsState {
    target_pid: AtomicU32,
    frames: Mutex<VecDeque<u64>>,
    start_qpc: u64,
    qpc_freq: u64,
}

static ETW_STATE: std::sync::OnceLock<Arc<EtwFpsState>> = std::sync::OnceLock::new();

fn etw_state() -> &'static Arc<EtwFpsState> {
    ETW_STATE.get_or_init(|| {
        let (mut qpc, mut freq) = (0i64, 0i64);
        unsafe {
            windows_sys::Win32::System::Performance::QueryPerformanceCounter(&mut qpc);
            windows_sys::Win32::System::Performance::QueryPerformanceFrequency(&mut freq);
        }
        Arc::new(EtwFpsState {
            target_pid: AtomicU32::new(0),
            frames: Mutex::new(VecDeque::with_capacity(512)),
            start_qpc: qpc.max(0) as u64,
            qpc_freq: freq.max(1) as u64,
        })
    })
}

unsafe extern "system" fn etw_callback(rec: *mut EVENT_RECORD) {
    let rec = unsafe { &*rec };
    if rec.EventHeader.EventDescriptor.Id != DXGKRNL_PRESENT_EVENT_ID {
        return;
    }
    let st = etw_state();
    let target = st.target_pid.load(Ordering::Relaxed);
    if target == 0 || rec.EventHeader.ProcessId != target {
        return;
    }
    let qpc = rec.EventHeader.TimeStamp.max(0) as u64;
    let ns = ((qpc.saturating_sub(st.start_qpc) as u128 * 1_000_000_000) / st.qpc_freq as u128) as u64;
    if let Ok(mut q) = st.frames.lock() {
        let cutoff = ns.saturating_sub(1_500_000_000);
        while q.front().is_some_and(|&t| t < cutoff) {
            q.pop_front();
        }
        q.push_back(ns);
    }
}

fn stop_etw_trace() {
    let mut props = TraceProps::new();
    let sname = wide(SESSION_NAME);
    unsafe { ControlTraceW(CONTROLTRACE_HANDLE { Value: 0 }, sname.as_ptr(), &mut props.props, EVENT_TRACE_CONTROL_STOP) };
}

fn run_etw_loop(running: Arc<AtomicBool>, denied: Arc<AtomicBool>) {
    stop_etw_trace();
    let mut props = TraceProps::new();
    let sname = wide(SESSION_NAME);
    let mut session = CONTROLTRACE_HANDLE { Value: 0 };
    let rc = unsafe { StartTraceW(&mut session, sname.as_ptr(), &mut props.props) };
    if rc != 0 {
        if rc == 5 {
            denied.store(true, Ordering::Relaxed);
        }
        return;
    }
    let rc2 = unsafe {
        EnableTraceEx2(
            session,
            &DXGKRNL_GUID,
            EVENT_CONTROL_CODE_ENABLE_PROVIDER,
            TRACE_LEVEL_INFORMATION as u8,
            DXGKRNL_KEYWORD_BASE,
            0,
            0,
            null(),
        )
    };
    if rc2 != 0 {
        stop_etw_trace();
        return;
    }

    let mut logger = sname.clone();
    let mut log: EVENT_TRACE_LOGFILEW = unsafe { std::mem::zeroed() };
    log.LoggerName = logger.as_mut_ptr();
    log.Anonymous1.ProcessTraceMode = PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
    log.Anonymous2.EventRecordCallback = Some(etw_callback);

    let trace_h = unsafe { OpenTraceW(&mut log) };
    if trace_h.Value != u64::MAX {
        unsafe { ProcessTrace(&trace_h, 1, null(), null()) };
        unsafe { CloseTrace(trace_h) };
    }
    if !running.load(Ordering::Relaxed) {
        stop_etw_trace();
    }
}

fn read_etw_fps(fg_pid: u32) -> Option<u32> {
    let st = etw_state();
    let prev = st.target_pid.swap(fg_pid, Ordering::Relaxed);
    if prev != fg_pid
        && let Ok(mut q) = st.frames.lock()
    {
        q.clear();
        return None;
    }
    let mut qpc = 0i64;
    unsafe { windows_sys::Win32::System::Performance::QueryPerformanceCounter(&mut qpc) };
    let now_ns = ((qpc.max(0) as u64).saturating_sub(st.start_qpc) as u128 * 1_000_000_000 / st.qpc_freq as u128) as u64;
    let mut q = st.frames.lock().ok()?;
    let slice = q.make_contiguous();
    compute_fps(slice, now_ns, 1_000_000_000)
}

// ---------- CPU Delta & Combined Collector ----------

struct CpuSampler {
    prev_idle: u64,
    prev_kernel: u64,
    prev_user: u64,
}

impl CpuSampler {
    fn new() -> Self {
        let mut s = Self { prev_idle: 0, prev_kernel: 0, prev_user: 0 };
        let _ = s.read_pct();
        s
    }

    fn ft_u64(ft: FILETIME) -> u64 {
        ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64
    }

    fn read_pct(&mut self) -> u32 {
        let (mut i, mut k, mut u): (FILETIME, FILETIME, FILETIME) = unsafe { std::mem::zeroed() };
        if unsafe { GetSystemTimes(&mut i, &mut k, &mut u) } == 0 {
            return 0;
        }
        let (idle, kernel, user) = (Self::ft_u64(i), Self::ft_u64(k), Self::ft_u64(u));
        let di = idle.saturating_sub(self.prev_idle);
        let dk = kernel.saturating_sub(self.prev_kernel);
        let du = user.saturating_sub(self.prev_user);
        (self.prev_idle, self.prev_kernel, self.prev_user) = (idle, kernel, user);
        let total = dk + du;
        if total == 0 { 0 } else { (((total.saturating_sub(di)) * 100) / total).min(100) as u32 }
    }
}

struct TelemetryCollector {
    cpu_name: String,
    cpu_sampler: CpuSampler,
    nvml: Option<NvmlReader>,
    dxgi_name: String,
    dxgi_luid: Option<(u32, i32)>,
    pdh_gpu: Option<PdhGpuUsage>,
    etw_denied: Arc<AtomicBool>,
    self_pid: u32,
    last_fg_pid: u32,
    last_fg_since: Instant,
}

impl TelemetryCollector {
    fn new(etw_denied: Arc<AtomicBool>) -> Self {
        let nvml = NvmlReader::open();
        let (dxgi_name, dxgi_luid) = if let Some((n, l)) = dxgi_primary_adapter() { (n, Some(l)) } else { ("GPU".into(), None) };
        let pdh_gpu = if nvml.is_none() { PdhGpuUsage::open() } else { None };
        Self {
            cpu_name: read_cpu_model(),
            cpu_sampler: CpuSampler::new(),
            nvml,
            dxgi_name,
            dxgi_luid,
            pdh_gpu,
            etw_denied,
            self_pid: unsafe { GetCurrentProcessId() },
            last_fg_pid: 0,
            last_fg_since: Instant::now(),
        }
    }

    fn collect(&mut self, hud_hwnd: HWND) -> HudSnapshot {
        let mut fg_pid = 0u32;
        unsafe {
            let fg = GetForegroundWindow();
            if !fg.is_null() && fg != hud_hwnd {
                GetWindowThreadProcessId(fg, &mut fg_pid);
            }
        }
        if fg_pid != 0 && fg_pid != self.self_pid {
            if fg_pid != self.last_fg_pid {
                self.last_fg_pid = fg_pid;
                self.last_fg_since = Instant::now();
            }
        } else {
            fg_pid = self.last_fg_pid;
        }

        let mahm = read_mahm_sensors();
        let cpu_temp_c = mahm.cpu_temp_c.or_else(read_hwinfo_cpu_temp);
        let cpu_pct = self.cpu_sampler.read_pct();
        let ram = booster::ram_status();
        let ram_total_gb = (ram.total_bytes as f64 / 1_073_741_824.0).round() as u64;
        let ram_used_gb = (ram.used_bytes() as f64 / 1_073_741_824.0).round() as u64;

        let (gpu_name, mut gpu_pct, mut gpu_temp_c) = if let Some(ref nv) = self.nvml {
            let (p, t) = nv.read();
            (nv.name.clone(), p, t)
        } else {
            let p = self.pdh_gpu.as_ref().and_then(|g| g.read_pct());
            let t = self.dxgi_luid.and_then(d3dkmt_gpu_temp);
            (self.dxgi_name.clone(), p, t)
        };
        if gpu_pct.is_none() {
            gpu_pct = mahm.gpu_pct;
        }
        if gpu_temp_c.is_none() {
            gpu_temp_c = mahm.gpu_temp_c;
        }

        let (rtss_fps, rtss_fg) = sync_rtss(fg_pid, None);
        let fps = rtss_fps.or_else(|| read_etw_fps(fg_pid));

        let snap = HudSnapshot {
            fps,
            etw_denied: self.etw_denied.load(Ordering::Relaxed) && rtss_fps.is_none(),
            rtss_active_fg: rtss_fg,
            cpu_name: self.cpu_name.clone(),
            cpu_pct,
            cpu_temp_c,
            ram_used_gb,
            ram_total_gb,
            gpu_name,
            gpu_pct,
            gpu_temp_c,
        };

        if rtss_fg || rtss_fps.is_some() {
            let line = format_hud_line(&snap);
            let _ = sync_rtss(fg_pid, Some(&line));
        }

        snap
    }
}

// ---------- Native Win32 Click-Through Top-Right Overlay Window ----------

struct OverlayState {
    hwnd: HWND,
    dpi: u32,
    snap: HudSnapshot,
    collector: TelemetryCollector,
    last_size: (i32, i32),
}

fn measure_text(hdc: HDC, text: &str) -> i32 {
    let w = wide(text);
    let mut sz = windows_sys::Win32::Foundation::SIZE { cx: 0, cy: 0 };
    unsafe { GetTextExtentPoint32W(hdc, w.as_ptr(), (w.len() - 1) as i32, &mut sz) };
    sz.cx
}

fn draw_seg(hdc: HDC, x: &mut i32, y0: i32, y1: i32, text: &str, color: COLORREF) {
    let mut r = RECT { left: *x, top: y0, right: *x + 1200, bottom: y1 };
    let w = wide(text);
    unsafe {
        SetTextColor(hdc, color);
        DrawTextW(hdc, w.as_ptr(), (w.len() - 1) as i32, &mut r, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
    }
    *x += measure_text(hdc, text);
}

fn place_and_size_overlay(ov: &mut OverlayState) {
    let s = |px: i32| (px * ov.dpi as i32) / 96;
    let line = format_hud_line(&ov.snap);
    let sdc = unsafe { GetDC(ov.hwnd) };
    let face = wide("Segoe UI");
    let font = unsafe {
        CreateFontW(
            -s(12), 0, 0, 0, FW_SEMIBOLD as i32, 0, 0, 0,
            DEFAULT_CHARSET as u32, OUT_DEFAULT_PRECIS as u32, CLIP_DEFAULT_PRECIS as u32, CLEARTYPE_QUALITY as u32, DEFAULT_PITCH as u32, face.as_ptr(),
        )
    };
    let old = unsafe { SelectObject(sdc, font) };
    let text_w = measure_text(sdc, &line);
    unsafe {
        SelectObject(sdc, old);
        DeleteObject(font);
        ReleaseDC(ov.hwnd, sdc);
    }
    let w = (text_w + s(24)).max(s(260));
    let h = s(28);

    // Track monitor of current foreground window cleanly.
    let fg = unsafe { GetForegroundWindow() };
    let mon = unsafe { MonitorFromWindow(if fg.is_null() || fg == ov.hwnd { ov.hwnd } else { fg }, MONITOR_DEFAULTTONEAREST) };
    let mut mi: MONITORINFO = unsafe { std::mem::zeroed() };
    mi.cbSize = size_of::<MONITORINFO>() as u32;
    let (mon_rc, work_rc) = if unsafe { GetMonitorInfoW(mon, &mut mi) } != 0 {
        (mi.rcMonitor, mi.rcWork)
    } else {
        let r = RECT { left: 0, top: 0, right: unsafe { GetSystemMetrics(SM_CXSCREEN) }, bottom: unsafe { GetSystemMetrics(SM_CYSCREEN) } };
        (r, r)
    };

    let mut fg_rc: RECT = unsafe { std::mem::zeroed() };
    let fg_covers = !fg.is_null()
        && fg != ov.hwnd
        && unsafe { GetWindowRect(fg, &mut fg_rc) } != 0
        && (fg_rc.right - fg_rc.left) >= (mon_rc.right - mon_rc.left) * 9 / 10
        && (fg_rc.bottom - fg_rc.top) >= (mon_rc.bottom - mon_rc.top) * 9 / 10;

    let margin = s(10);
    let x = mon_rc.right - w - margin;
    let y = if fg_covers { mon_rc.top + margin } else { work_rc.top + margin };

    unsafe {
        SetWindowPos(ov.hwnd, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE);
        if ov.last_size != (w, h) {
            ov.last_size = (w, h);
            let rgn = CreateRoundRectRgn(0, 0, w + 1, h + 1, s(8), s(8));
            if SetWindowRgn(ov.hwnd, rgn, 1) == 0 && !rgn.is_null() {
                DeleteObject(rgn);
            }
        }
    }
}

fn paint_overlay(ov: &OverlayState, hdc: HDC, rc: RECT) {
    let s = |px: i32| (px * ov.dpi as i32) / 96;
    let face = wide("Segoe UI");
    let f_bold = unsafe {
        CreateFontW(
            -s(12), 0, 0, 0, FW_SEMIBOLD as i32, 0, 0, 0,
            DEFAULT_CHARSET as u32, OUT_DEFAULT_PRECIS as u32, CLIP_DEFAULT_PRECIS as u32, CLEARTYPE_QUALITY as u32, DEFAULT_PITCH as u32, face.as_ptr(),
        )
    };
    unsafe {
        SetBkMode(hdc, TRANSPARENT as i32);
        let bg = CreateSolidBrush(C_HUD_BG);
        FillRect(hdc, &rc, bg);
        DeleteObject(bg);
        let br = CreateSolidBrush(C_HUD_BORDER);
        FrameRect(hdc, &rc, br);
        DeleteObject(br);
        // Subtle top-left accent strip.
        let acc = CreateSolidBrush(C_HUD_ACCENT);
        FillRect(hdc, &RECT { left: 0, top: 0, right: s(3), bottom: rc.bottom }, acc);
        DeleteObject(acc);
        SelectObject(hdc, f_bold);
    }

    let mut x = s(12);
    let (y0, y1) = (0, rc.bottom);

    let (fps_txt, fps_col) = match ov.snap.fps {
        Some(f) if f >= 60 => (format!("FPS : {f}"), C_HUD_GREEN),
        Some(f) if f >= 30 => (format!("FPS : {f}"), C_HUD_AMBER),
        Some(f) => (format!("FPS : {f}"), C_HUD_RED),
        None if ov.snap.etw_denied => ("FPS : -- (Admin)".into(), C_HUD_AMBER),
        None => ("FPS : --".into(), C_HUD_MUTED),
    };
    draw_seg(hdc, &mut x, y0, y1, &fps_txt, fps_col);
    draw_seg(hdc, &mut x, y0, y1, "  |  ", C_HUD_BORDER);

    let cpu_txt = match ov.snap.cpu_temp_c {
        Some(t) => format!("{} : {}% {t}\u{00B0}C", ov.snap.cpu_name, ov.snap.cpu_pct),
        None => format!("{} : {}%", ov.snap.cpu_name, ov.snap.cpu_pct),
    };
    let cpu_col = match ov.snap.cpu_temp_c {
        Some(t) if t >= 85 => C_HUD_RED,
        Some(t) if t >= 75 => C_HUD_AMBER,
        _ => C_HUD_TEXT,
    };
    draw_seg(hdc, &mut x, y0, y1, &cpu_txt, cpu_col);
    draw_seg(hdc, &mut x, y0, y1, "  |  ", C_HUD_BORDER);

    let ram_txt = if ov.snap.ram_total_gb > 0 {
        format!("RAM : {}/{} GB", ov.snap.ram_used_gb, ov.snap.ram_total_gb)
    } else {
        "RAM : --".into()
    };
    draw_seg(hdc, &mut x, y0, y1, &ram_txt, C_HUD_TEXT);
    draw_seg(hdc, &mut x, y0, y1, "  |  ", C_HUD_BORDER);

    let gpu_load = match ov.snap.gpu_pct {
        Some(p) => format!("{p}%"),
        None => "--%".into(),
    };
    draw_seg(hdc, &mut x, y0, y1, &format!("{} : {gpu_load}", ov.snap.gpu_name), C_HUD_TEXT);
    if let Some(t) = ov.snap.gpu_temp_c {
        let t_col = if t >= 85 { C_HUD_RED } else if t >= 75 { C_HUD_AMBER } else { C_HUD_GREEN };
        draw_seg(hdc, &mut x, y0, y1, "  Suhu GPU : ", C_HUD_MUTED);
        draw_seg(hdc, &mut x, y0, y1, &format!("{t}\u{00B0}C"), t_col);
    }

    unsafe { DeleteObject(f_bold) };
}

unsafe extern "system" fn overlay_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut OverlayState;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    }
    let ov = unsafe { &mut *ptr };
    match msg {
        WM_ERASEBKGND => 1,
        WM_NCHITTEST => HTTRANSPARENT as isize,
        WM_TIMER if wp == TIMER_HUD => {
            ov.snap = ov.collector.collect(hwnd);
            if ov.snap.rtss_active_fg {
                if unsafe { IsWindowVisible(hwnd) != 0 } {
                    unsafe { ShowWindow(hwnd, SW_HIDE) };
                }
            } else {
                let d = unsafe { GetDpiForWindow(hwnd) };
                if d > 0 {
                    ov.dpi = d;
                }
                place_and_size_overlay(ov);
                if unsafe { IsWindowVisible(hwnd) == 0 } {
                    unsafe { ShowWindow(hwnd, SW_SHOWNA) };
                }
                unsafe { InvalidateRect(hwnd, null(), 0) };
            }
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
            paint_overlay(ov, mem, rc);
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
            unsafe { DestroyWindow(hwnd) };
            0
        }
        WM_DESTROY => {
            let _ = sync_rtss(0, None);
            unsafe {
                KillTimer(hwnd, TIMER_HUD);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
                PostQuitMessage(0);
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// Manages the lifecycle of the Game Boost corner HUD + background ETW FPS tracer.
#[derive(Default)]
pub struct HudController {
    pub active: bool,
    pub etw_denied: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
    overlay_hwnd: Arc<Mutex<isize>>,
    overlay_thread: Option<JoinHandle<()>>,
    etw_thread: Option<JoinHandle<()>>,
}

impl HudController {
    pub fn rtss_running() -> bool {
        let h = unsafe { OpenFileMappingW(FILE_MAP_READ, 0, wide("RTSSSharedMemoryV2").as_ptr()) };
        if h.is_null() {
            false
        } else {
            unsafe { CloseHandle(h) };
            true
        }
    }

    pub fn is_elevated() -> bool {
        #[link(name = "shell32")]
        unsafe extern "system" {
            fn IsUserAnAdmin() -> i32;
        }
        unsafe { IsUserAnAdmin() != 0 }
    }

    pub fn start(&mut self) {
        if self.active {
            return;
        }
        self.etw_denied = Arc::new(AtomicBool::new(false));
        self.running = Arc::new(AtomicBool::new(true));

        let etw_run = self.running.clone();
        let etw_den = self.etw_denied.clone();
        self.etw_thread = Some(thread::spawn(move || run_etw_loop(etw_run, etw_den)));

        let ov_run = self.running.clone();
        let ov_den = self.etw_denied.clone();
        let hwnd_slot = self.overlay_hwnd.clone();
        self.overlay_thread = Some(thread::spawn(move || {
            let hinst: HINSTANCE = unsafe { GetModuleHandleW(null()) };
            let cls = wide("YuukaaHudOverlayWnd");
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(overlay_wnd_proc),
                hInstance: hinst,
                lpszClassName: cls.as_ptr(),
                ..unsafe { std::mem::zeroed() }
            };
            unsafe { RegisterClassW(&wc) };
            let hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                    cls.as_ptr(),
                    wide("Yuukaa HUD").as_ptr(),
                    WS_POPUP,
                    0, 0, 420, 28,
                    null_mut(), null_mut(), hinst, null(),
                )
            };
            if hwnd.is_null() {
                return;
            }
            if let Ok(mut slot) = hwnd_slot.lock() {
                *slot = hwnd as isize;
            }
            unsafe { SetLayeredWindowAttributes(hwnd, 0, 226, LWA_ALPHA) };

            let mut collector = TelemetryCollector::new(ov_den);
            let snap = collector.collect(hwnd);
            let mut ov = Box::new(OverlayState {
                hwnd,
                dpi: unsafe { GetDpiForWindow(hwnd) }.max(96),
                snap,
                collector,
                last_size: (0, 0),
            });
            place_and_size_overlay(&mut ov);
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(ov) as isize);
                if ov_run.load(Ordering::Relaxed) {
                    ShowWindow(hwnd, SW_SHOWNA);
                    SetTimer(hwnd, TIMER_HUD, HUD_REFRESH_MS, None);
                } else {
                    DestroyWindow(hwnd);
                }
            }
            let mut msg: MSG = unsafe { std::mem::zeroed() };
            while unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
                unsafe {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            if let Ok(mut slot) = hwnd_slot.lock() {
                *slot = 0;
            }
        }));
        self.active = true;
    }

    pub fn stop(&mut self) {
        if !self.active {
            return;
        }
        self.running.store(false, Ordering::Relaxed);
        stop_etw_trace();
        if let Ok(slot) = self.overlay_hwnd.lock()
            && *slot != 0
        {
            unsafe { PostMessageW(*slot as HWND, WM_CLOSE, 0, 0) };
        }
        if let Some(h) = self.overlay_thread.take() {
            let _ = h.join();
        }
        if let Some(h) = self.etw_thread.take() {
            let _ = h.join();
        }
        let _ = sync_rtss(0, None);
        self.active = false;
    }
}

impl Drop for HudController {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compacts_cpu_and_gpu_names_cleanly() {
        assert_eq!(compact_cpu_name("13th Gen Intel(R) Core(TM) i5-13400F"), "i5-13400F");
        assert_eq!(compact_cpu_name("AMD Ryzen 7 7800X3D 8-Core Processor"), "Ryzen 7 7800X3D");
        assert_eq!(compact_gpu_name("NVIDIA GeForce RTX 4060"), "RTX 4060");
        assert_eq!(compact_gpu_name("AMD Radeon RX 7800 XT"), "RX 7800 XT");
    }

    #[test]
    fn computes_fps_from_frame_timestamps() {
        // 121 frames spanning 1.000 s => 120 FPS.
        let step = 1_000_000_000u64 / 120;
        let frames: Vec<u64> = (0..=120).map(|i| i * step).collect();
        let last = *frames.last().unwrap();
        assert_eq!(compute_fps(&frames, last, 1_000_000_000), Some(120));
        assert_eq!(compute_fps(&[100], 200, 1_000_000_000), None);
        assert_eq!(compute_fps(&frames, last + 5_000_000_000, 1_000_000_000), None);
    }

    #[test]
    fn formats_compact_hud_line() {
        let snap = HudSnapshot {
            fps: Some(120),
            cpu_name: "i5-13400F".into(),
            cpu_pct: 32,
            cpu_temp_c: Some(50),
            ram_used_gb: 17,
            ram_total_gb: 64,
            gpu_name: "RTX 4060".into(),
            gpu_pct: Some(100),
            gpu_temp_c: Some(70),
            ..Default::default()
        };
        let line = format_hud_line(&snap);
        assert!(line.contains("FPS : 120"));
        assert!(line.contains("i5-13400F : 32% 50\u{00B0}C"));
        assert!(line.contains("RAM : 17/64 GB"));
        assert!(line.contains("RTX 4060 : 100%  Suhu GPU : 70\u{00B0}C"));
    }
}
