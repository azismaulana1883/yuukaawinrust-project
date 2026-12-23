//! Dynamic VRAM Focus & per-process GPU memory monitor (vendor-agnostic: NVIDIA, AMD, Intel).
//!
//! Uses Windows WDDM universal APIs (`DXGI`, `PDH \GPU Adapter Memory`, `PDH \GPU Process Memory`,
//! and `D3DKMTSetProcessSchedulingPriorityClass` in `gdi32.dll`) plus optional NVML enrichment on NVIDIA.
//! Supports automatic foreground waking for browsers on Alt+Tab and automatic focus switching when
//! opening another game.

use std::{
    collections::HashMap,
    ffi::c_void,
    ptr::{null, null_mut},
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, FreeLibrary, GetLastError, HANDLE, HWND, LPARAM, LUID, RECT},
    Graphics::Gdi::{HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, GetMonitorInfoW},
    Security::{
        AdjustTokenPrivileges, GetTokenInformation, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW,
        SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_ELEVATION, TOKEN_PRIVILEGES, TOKEN_QUERY,
        TokenElevation,
    },
    System::{
        LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW},
        Performance::*,
        Threading::{
            GetCurrentProcess, HIGH_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS, OpenProcess, OpenProcessToken,
            PROCESS_ALL_ACCESS, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION, SetPriorityClass,
        },
    },
    UI::WindowsAndMessaging::{
        EnumWindows, GW_OWNER, GWL_EXSTYLE, GetForegroundWindow, GetWindow, GetWindowLongPtrW,
        GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SW_MINIMIZE, ShowWindow,
        WS_EX_TOOLWINDOW,
    },
};

use crate::sleeper::{self, SleepState};

const D3DKMT_PRIO_IDLE: i32 = 0;
const D3DKMT_PRIO_BELOW_NORMAL: i32 = 1;
const D3DKMT_PRIO_NORMAL: i32 = 2;
const D3DKMT_PRIO_HIGH: i32 = 4;

const AUTO_GAME_VRAM_MIN_BYTES: u64 = 150 * 1024 * 1024;
const BG_RETHROTTLE_DEBOUNCE_MS: u64 = 2000;
const BACKGROUND_MINIMIZE_MIN_VRAM: u64 = 20 * 1024 * 1024;

/// Web browsers woken instantly on Alt+Tab (never killed/suspended so tabs stay intact).
const BROWSER_PROCS: &[&str] = &[
    "chrome.exe",
    "msedge.exe",
    "brave.exe",
    "firefox.exe",
    "opera.exe",
    "vivaldi.exe",
    "arc.exe",
    "chromium.exe",
];

/// Heavy GPU-accelerated helpers safe to deprioritize in background while gaming.
const HEAVY_BG_PROCS: &[&str] = &[
    "discord.exe",
    "steamwebhelper.exe",
    "epicwebhelper.exe",
    "promecefpluginhost.exe",
    "wps.exe",
    "code.exe",
    "spotify.exe",
    "crossdeviceresume.exe",
    "adobeupdater.exe",
    "onedrive.exe",
    "dropbox.exe",
];

/// Shells, system utilities, and editors that should not trigger Auto-Follow as a "game".
const NON_GAME_FOREGROUND_PROCS: &[&str] = &[
    "explorer.exe",
    "rust-explorer.exe",
    "topbar.exe",
    "reshell.exe",
    "rs-shell.exe",
    "rs.exe",
    "rs-launcher.exe",
    "cmd.exe",
    "powershell.exe",
    "pwsh.exe",
    "windowsterminal.exe",
    "taskmgr.exe",
    "rtaskmgr-win32.exe",
    "task manager.exe",
    "yuukaacleaner.exe",
    "yuukaasnip.exe",
    "yuukaadiskhealth.exe",
    "winnyuukui.exe",
    "winnyuukui-x86.exe",
    "rs-wallpaper.exe",
    "notepad.exe",
    "notepad++.exe",
    "steam.exe",
    "epicgameslauncher.exe",
    "rtss.exe",
    "msiafterburner.exe",
    "hwinfo64.exe",
    "hwinfo32.exe",
    "applicationframehost.exe",
    "shellexperiencehost.exe",
    "startmenuexperiencehost.exe",
    "searchhost.exe",
    "textinputhost.exe",
    "lockapp.exe",
    "openwith.exe",
];

/// Extra display/driver/overlay executables protected from GPU demotion or minimization.
const GPU_PROTECTED_PROCS: &[&str] = &[
    "rtss.exe",
    "rtsshooksloader64.exe",
    "rtsshooksloader.exe",
    "msiafterburner.exe",
    "hwinfo64.exe",
    "nvcontainer.exe",
    "nvidia overlay.exe",
    "nvdisplay.container.exe",
    "radeonsoftware.exe",
    "amdrsserv.exe",
    "amddvr.exe",
    "igcctray.exe",
    "rust-explorer.exe",
    "yuukaasnip.exe",
    "yuukaadiskhealth.exe",
    "winnyuukui.exe",
    "openwith.exe",
    "textinputhost.exe",
    "startmenuexperiencehost.exe",
    "shellexperiencehost.exe",
    "shellhost.exe",
    "shellappruntime.exe",
    "applicationframehost.exe",
];

/// Hardware GPU adapter metadata discovered via DXGI (works for NVIDIA, AMD, and Intel).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VramAdapterInfo {
    pub name: String,
    pub vendor_id: u32,
    pub luid: (u32, i32), // (LowPart, HighPart)
    pub dedicated_total_bytes: u64,
    pub shared_total_bytes: u64,
}

impl VramAdapterInfo {
    pub fn vendor_label(&self) -> &'static str {
        match self.vendor_id {
            0x10DE => "NVIDIA",
            0x1002 | 0x1022 => "AMD",
            0x8086 => "Intel",
            0 => "GPU",
            _ => "GPU",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ProcGpuRole {
    Protected,
    TargetGame,
    AutoGame,
    Browser,
    HeavyBackground,
    Normal,
}

impl ProcGpuRole {
    pub fn label(self) -> &'static str {
        match self {
            ProcGpuRole::Protected => "System",
            ProcGpuRole::TargetGame => "TARGET GAME",
            ProcGpuRole::AutoGame => "AUTO GAME",
            ProcGpuRole::Browser => "Browser",
            ProcGpuRole::HeavyBackground => "Heavy BG",
            ProcGpuRole::Normal => "Normal",
        }
    }
}

#[derive(Clone, Debug)]
pub struct ProcessVramEntry {
    pub pid: u32,
    pub name: String,
    pub dedicated_bytes: u64,
    pub shared_bytes: u64,
    pub ram_bytes: u64,
    pub gpu_prio: Option<i32>,
    pub role: ProcGpuRole,
}

#[derive(Clone, Debug, Default)]
pub struct VramSnapshot {
    pub adapter: VramAdapterInfo,
    pub dedicated_used_bytes: u64,
    pub shared_used_bytes: u64,
    pub elevated: bool,
    pub procs: Vec<ProcessVramEntry>,
}

/// Active VRAM Focus session state with full restore history.
#[derive(Clone, Debug)]
pub struct VramFocusSession {
    pub active: bool,
    pub auto_switch_game: bool,
    pub auto_minimize_bg: bool,
    pub pause_wallpaper: bool,
    pub pinned_game: Option<(u32, String)>,
    pub active_game_pid: Option<u32>,
    pub active_game_name: String,
    pub saved_gpu_prio: HashMap<u32, i32>,
    pub demoted_gpu_pids: HashMap<u32, String>,
    pub boosted_cpu_pid: Option<u32>,
    pub paused_wallpaper_pids: Vec<u32>,
    pub browser_awake_exe: Option<String>,
    pub last_fg_pid: u32,
    pub last_fg_exe: String,
    pub non_browser_since_ms: Option<u64>,
    pub bg_minimized_once_for_fg: bool,
    pub status_note: String,
}

impl Default for VramFocusSession {
    fn default() -> Self {
        Self {
            active: false,
            auto_switch_game: true,
            auto_minimize_bg: true,
            pause_wallpaper: true,
            pinned_game: None,
            active_game_pid: None,
            active_game_name: String::new(),
            saved_gpu_prio: HashMap::new(),
            demoted_gpu_pids: HashMap::new(),
            boosted_cpu_pid: None,
            paused_wallpaper_pids: Vec::new(),
            browser_awake_exe: None,
            last_fg_pid: 0,
            last_fg_exe: String::new(),
            non_browser_since_ms: None,
            bg_minimized_once_for_fg: false,
            status_note: "Standby — select a game or use Auto-Follow.".into(),
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub fn gpu_prio_label(prio: Option<i32>) -> &'static str {
    match prio {
        Some(0) => "Idle",
        Some(1) => "Below",
        Some(2) => "Normal",
        Some(3) => "Above",
        Some(4) => "High",
        Some(5) => "Realtime",
        Some(_) => "Custom",
        None => "--",
    }
}

pub fn is_browser_exe(lower_exe: &str) -> bool {
    BROWSER_PROCS.contains(&lower_exe)
}

pub fn is_heavy_bg_exe(lower_exe: &str) -> bool {
    HEAVY_BG_PROCS.contains(&lower_exe) || lower_exe.contains("webhelper") || lower_exe.contains("cef")
}

pub fn is_gpu_protected(name: &str, pid: u32) -> bool {
    if sleeper::is_protected_process(name, pid, std::process::id()) {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    GPU_PROTECTED_PROCS.contains(&lower.as_str())
}

pub fn is_game_candidate(lower_exe: &str, pid: u32, dedicated_vram: u64, is_fullscreen: bool) -> bool {
    if lower_exe.is_empty() || is_gpu_protected(lower_exe, pid) || is_browser_exe(lower_exe) || is_heavy_bg_exe(lower_exe) {
        return false;
    }
    if NON_GAME_FOREGROUND_PROCS.contains(&lower_exe) {
        return false;
    }
    dedicated_vram >= AUTO_GAME_VRAM_MIN_BYTES || is_fullscreen
}

pub fn is_elevated() -> bool {
    unsafe {
        let mut tok: HANDLE = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok) == 0 {
            return false;
        }
        let mut elev = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut ret = 0u32;
        let ok = GetTokenInformation(tok, TokenElevation, (&mut elev as *mut TOKEN_ELEVATION).cast(), size_of::<TOKEN_ELEVATION>() as u32, &mut ret) != 0;
        CloseHandle(tok);
        ok && elev.TokenIsElevated != 0
    }
}

fn enable_privilege(name: &str) -> bool {
    unsafe {
        let mut tok: HANDLE = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut tok) == 0 {
            return false;
        }
        let w = wide(name);
        let mut luid = LUID { LowPart: 0, HighPart: 0 };
        let ok = if LookupPrivilegeValueW(null(), w.as_ptr(), &mut luid) != 0 {
            let tp = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }],
            };
            AdjustTokenPrivileges(tok, 0, &tp, 0, null_mut(), null_mut()) != 0 && GetLastError() == 0
        } else {
            false
        };
        CloseHandle(tok);
        ok
    }
}

pub fn enable_admin_privileges() {
    let _ = enable_privilege("SeDebugPrivilege");
    let _ = enable_privilege("SeIncreaseBasePriorityPrivilege");
}

// ---------- DXGI Universal Adapter Discovery (NVIDIA + AMD + Intel) ----------

#[repr(C)]
struct DxgiGuid(u32, u16, u16, [u8; 8]);
const IID_IDXGIFACTORY1: DxgiGuid = DxgiGuid(0x770aae78, 0xf26f, 0x4dba, [0xa8, 0x29, 0x25, 0x3c, 0x83, 0xd1, 0xb3, 0x87]);

#[link(name = "dxgi")]
unsafe extern "system" {
    fn CreateDXGIFactory1(riid: *const DxgiGuid, out: *mut *mut c_void) -> i32;
}

/// Selects the best hardware GPU adapter (prefers highest dedicated VRAM, e.g. discrete AMD/NVIDIA over iGPU).
pub fn select_best_adapter(candidates: Vec<VramAdapterInfo>) -> Option<VramAdapterInfo> {
    candidates.into_iter().max_by_key(|a| (a.dedicated_total_bytes, a.shared_total_bytes))
}

pub fn detect_primary_gpu() -> VramAdapterInfo {
    let mut found = Vec::new();
    unsafe {
        let mut factory: *mut c_void = null_mut();
        if CreateDXGIFactory1(&IID_IDXGIFACTORY1, &mut factory) != 0 || factory.is_null() {
            return VramAdapterInfo::default();
        }
        let vtbl_f = *(factory as *const *const usize);
        let enum1: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32 = std::mem::transmute_copy(&*vtbl_f.add(12));
        let rel_f: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute_copy(&*vtbl_f.add(2));

        let mut idx = 0u32;
        loop {
            let mut ad: *mut c_void = null_mut();
            if enum1(factory, idx, &mut ad) != 0 || ad.is_null() {
                break;
            }
            idx += 1;
            let vtbl_a = *(ad as *const *const usize);
            let get_desc1: unsafe extern "system" fn(*mut c_void, *mut u8) -> i32 = std::mem::transmute_copy(&*vtbl_a.add(10));
            let rel_a: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute_copy(&*vtbl_a.add(2));

            let mut d = [0u8; 312];
            if get_desc1(ad, d.as_mut_ptr()) == 0 {
                let flags = u32::from_le_bytes([d[304], d[305], d[306], d[307]]);
                let w: Vec<u16> = d[..256]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .take_while(|&c| c != 0)
                    .collect();
                let name = String::from_utf16_lossy(&w).trim().to_string();
                if flags & 2 == 0 && !name.to_ascii_lowercase().contains("basic render") {
                    let u64_at = |o: usize| u64::from_le_bytes(d[o..o + 8].try_into().unwrap_or([0; 8]));
                    found.push(VramAdapterInfo {
                        name,
                        vendor_id: u32::from_le_bytes([d[256], d[257], d[258], d[259]]),
                        luid: (
                            u32::from_le_bytes([d[296], d[297], d[298], d[299]]),
                            i32::from_le_bytes([d[300], d[301], d[302], d[303]]),
                        ),
                        dedicated_total_bytes: u64_at(272),
                        shared_total_bytes: u64_at(288),
                    });
                }
            }
            rel_a(ad);
        }
        rel_f(factory);
    }
    select_best_adapter(found).unwrap_or_default()
}

// ---------- Optional NVIDIA NVML Memory Cross-Check ----------

#[repr(C)]
struct NvmlMemory {
    total: u64,
    free: u64,
    used: u64,
}

fn try_nvml_used_total() -> Option<(u64, u64)> {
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
        let get_mem = GetProcAddress(lib, c"nvmlDeviceGetMemoryInfo".as_ptr().cast());
        let shutdown = GetProcAddress(lib, c"nvmlShutdown".as_ptr().cast());
        let mut out = None;
        if let (Some(i_f), Some(h_f), Some(m_f)) = (init, by_idx, get_mem) {
            let init_fn: unsafe extern "C" fn() -> i32 = std::mem::transmute(i_f);
            let by_idx_fn: unsafe extern "C" fn(u32, *mut usize) -> i32 = std::mem::transmute(h_f);
            let mem_fn: unsafe extern "C" fn(usize, *mut NvmlMemory) -> i32 = std::mem::transmute(m_f);
            if init_fn() == 0 {
                let mut dev = 0usize;
                if by_idx_fn(0, &mut dev) == 0 {
                    let mut m = NvmlMemory { total: 0, free: 0, used: 0 };
                    if mem_fn(dev, &mut m) == 0 && m.total > 0 {
                        out = Some((m.used, m.total));
                    }
                }
                if let Some(s_f) = shutdown {
                    let s_fn: unsafe extern "C" fn() -> i32 = std::mem::transmute(s_f);
                    let _ = s_fn();
                }
            }
        }
        FreeLibrary(lib);
        out
    }
}

// ---------- PDH Universal GPU Memory Counters (NVIDIA + AMD + Intel) ----------

/// Parses a Windows PDH GPU memory instance name:
/// - `pid_1234_luid_0x00000000_0x0000cba3_phys_0` -> `(Some(1234), (0x0000cba3, 0))`
/// - `luid_0x00000000_0x0000cba3_phys_0` -> `(None, (0x0000cba3, 0))`
pub fn parse_gpu_mem_instance(instance: &str) -> Option<(Option<u32>, (u32, i32))> {
    let lower = instance.trim().to_ascii_lowercase();
    let pid = if let Some(rest) = lower.strip_prefix("pid_") {
        let end = rest.find('_')?;
        Some(rest[..end].parse::<u32>().ok()?)
    } else {
        None
    };

    let luid_pos = lower.find("luid_0x")?;
    let mut parts = lower[luid_pos + 5..].split('_');
    let high_str = parts.next()?.strip_prefix("0x")?;
    let low_str = parts.next()?.strip_prefix("0x")?;
    let high = u32::from_str_radix(high_str, 16).ok()? as i32;
    let low = u32::from_str_radix(low_str, 16).ok()?;
    Some((pid, (low, high)))
}

pub fn luid_matches(target: (u32, i32), parsed: (u32, i32)) -> bool {
    if target == (0, 0) {
        return true;
    }
    target == parsed
}

unsafe fn pwstr_to_string(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    unsafe {
        while len < 512 && *ptr.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
    }
}

fn collect_pdh_gpu_counter(query: PDH_HQUERY, counter: PDH_HCOUNTER) -> Vec<(String, u64)> {
    let mut out = Vec::new();
    unsafe {
        let (mut size, mut count) = (0u32, 0u32);
        let rc = PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, null_mut());
        if rc != 0x8000_07D2 || size == 0 {
            let _ = query;
            return out;
        }
        let mut buf = vec![0u64; size as usize / 8 + 8];
        let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
        if PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, items) != 0 {
            return out;
        }
        for i in 0..count as usize {
            let it = &*items.add(i);
            if it.FmtValue.CStatus == 0 {
                let v = it.FmtValue.Anonymous.doubleValue;
                if v.is_finite() && v > 0.0 {
                    out.push((pwstr_to_string(it.szName), v.round() as u64));
                }
            }
        }
    }
    out
}

/// Samples system-wide & per-PID Dedicated and Shared GPU memory across NVIDIA, AMD, and Intel GPUs.
pub fn sample_gpu_memory(adapter: &VramAdapterInfo) -> (u64, u64, HashMap<u32, (u64, u64)>) {
    let mut ad_ded = 0u64;
    let mut ad_shd = 0u64;
    let mut per_pid: HashMap<u32, (u64, u64)> = HashMap::new();

    unsafe {
        let mut q: PDH_HQUERY = null_mut();
        if PdhOpenQueryW(null(), 0, &mut q) == 0 {
            let mut c_ad_ded: PDH_HCOUNTER = null_mut();
            let mut c_ad_shd: PDH_HCOUNTER = null_mut();
            let mut c_pr_ded: PDH_HCOUNTER = null_mut();
            let mut c_pr_shd: PDH_HCOUNTER = null_mut();

            let ok1 = PdhAddEnglishCounterW(q, wide(r"\GPU Adapter Memory(*)\Dedicated Usage").as_ptr(), 0, &mut c_ad_ded) == 0;
            let ok2 = PdhAddEnglishCounterW(q, wide(r"\GPU Adapter Memory(*)\Shared Usage").as_ptr(), 0, &mut c_ad_shd) == 0;
            let ok3 = PdhAddEnglishCounterW(q, wide(r"\GPU Process Memory(*)\Dedicated Usage").as_ptr(), 0, &mut c_pr_ded) == 0;
            let ok4 = PdhAddEnglishCounterW(q, wide(r"\GPU Process Memory(*)\Shared Usage").as_ptr(), 0, &mut c_pr_shd) == 0;

            if PdhCollectQueryData(q) == 0 {
                if ok1 {
                    for (inst, val) in collect_pdh_gpu_counter(q, c_ad_ded) {
                        if parse_gpu_mem_instance(&inst).is_some_and(|(p, l)| p.is_none() && luid_matches(adapter.luid, l)) {
                            ad_ded = ad_ded.saturating_add(val);
                        }
                    }
                }
                if ok2 {
                    for (inst, val) in collect_pdh_gpu_counter(q, c_ad_shd) {
                        if parse_gpu_mem_instance(&inst).is_some_and(|(p, l)| p.is_none() && luid_matches(adapter.luid, l)) {
                            ad_shd = ad_shd.saturating_add(val);
                        }
                    }
                }
                if ok3 {
                    for (inst, val) in collect_pdh_gpu_counter(q, c_pr_ded) {
                        if let Some((Some(pid), l)) = parse_gpu_mem_instance(&inst)
                            && luid_matches(adapter.luid, l)
                        {
                            let entry = per_pid.entry(pid).or_insert((0, 0));
                            entry.0 = entry.0.saturating_add(val);
                        }
                    }
                }
                if ok4 {
                    for (inst, val) in collect_pdh_gpu_counter(q, c_pr_shd) {
                        if let Some((Some(pid), l)) = parse_gpu_mem_instance(&inst)
                            && luid_matches(adapter.luid, l)
                        {
                            let entry = per_pid.entry(pid).or_insert((0, 0));
                            entry.1 = entry.1.saturating_add(val);
                        }
                    }
                }
            }
            PdhCloseQuery(q);
        }
    }

    if ad_ded == 0 {
        ad_ded = per_pid.values().map(|v| v.0).sum();
    }
    if adapter.vendor_id == 0x10DE
        && let Some((nv_used, _nv_total)) = try_nvml_used_total()
    {
        ad_ded = ad_ded.max(nv_used);
    }
    (ad_ded, ad_shd, per_pid)
}

// ---------- D3DKMT Cross-Process GPU Scheduling Priority (NVIDIA + AMD + Intel) ----------

struct D3dkmtApi {
    get_prio: unsafe extern "system" fn(HANDLE, *mut i32) -> i32,
    set_prio: unsafe extern "system" fn(HANDLE, i32) -> i32,
}

fn load_d3dkmt() -> Option<D3dkmtApi> {
    unsafe {
        let mut gdi = GetModuleHandleW(wide("gdi32.dll").as_ptr());
        if gdi.is_null() {
            gdi = LoadLibraryW(wide("gdi32.dll").as_ptr());
        }
        if gdi.is_null() {
            return None;
        }
        let g = GetProcAddress(gdi, c"D3DKMTGetProcessSchedulingPriorityClass".as_ptr().cast())?;
        let s = GetProcAddress(gdi, c"D3DKMTSetProcessSchedulingPriorityClass".as_ptr().cast())?;
        Some(D3dkmtApi {
            get_prio: std::mem::transmute(g),
            set_prio: std::mem::transmute(s),
        })
    }
}

fn open_proc_for_gpu(pid: u32) -> HANDLE {
    if pid <= 4 {
        return null_mut();
    }
    unsafe {
        let mut h = OpenProcess(PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            h = OpenProcess(PROCESS_ALL_ACCESS, 0, pid);
        }
        h
    }
}

pub fn get_gpu_prio(pid: u32) -> Option<i32> {
    if pid <= 4 {
        return None;
    }
    let api = load_d3dkmt()?;
    unsafe {
        let mut h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            h = OpenProcess(PROCESS_ALL_ACCESS, 0, pid);
        }
        if h.is_null() {
            return None;
        }
        let mut p = 0i32;
        let st = (api.get_prio)(h, &mut p);
        CloseHandle(h);
        (st >= 0).then_some(p)
    }
}

pub fn set_gpu_prio(pid: u32, prio: i32, saved: &mut HashMap<u32, i32>) -> bool {
    let Some(api) = load_d3dkmt() else {
        return false;
    };
    let h = open_proc_for_gpu(pid);
    if h.is_null() {
        return false;
    }
    unsafe {
        saved.entry(pid).or_insert_with(|| {
            let mut cur = D3DKMT_PRIO_NORMAL;
            if (api.get_prio)(h, &mut cur) >= 0 {
                cur
            } else {
                D3DKMT_PRIO_NORMAL
            }
        });
        let ok = (api.set_prio)(h, prio) >= 0;
        CloseHandle(h);
        ok
    }
}

pub fn restore_gpu_prio(pid: u32, saved: &mut HashMap<u32, i32>) {
    let Some(prev) = saved.remove(&pid) else {
        return;
    };
    let Some(api) = load_d3dkmt() else {
        return;
    };
    let h = open_proc_for_gpu(pid);
    if !h.is_null() {
        unsafe {
            let _ = (api.set_prio)(h, prev);
            CloseHandle(h);
        }
    }
}

fn set_cpu_prio(pid: u32, class: u32) -> bool {
    let h = open_proc_for_gpu(pid);
    if h.is_null() {
        return false;
    }
    let ok = unsafe { SetPriorityClass(h, class) != 0 };
    unsafe { CloseHandle(h) };
    ok
}

// ---------- Window / Fullscreen / Minimize Helpers ----------

fn foreground_info() -> (HWND, u32, String) {
    let mut pid = 0u32;
    let hwnd = unsafe { GetForegroundWindow() };
    if !hwnd.is_null() {
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    }
    let exe = sleeper::process_exe_name(pid).unwrap_or_default();
    (hwnd, pid, exe)
}

fn is_window_fullscreen(hwnd: HWND) -> bool {
    if hwnd.is_null() {
        return false;
    }
    unsafe {
        let mut wr: RECT = std::mem::zeroed();
        if GetWindowRect(hwnd, &mut wr) == 0 {
            return false;
        }
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if mon.is_null() {
            return false;
        }
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(mon, &mut mi) == 0 {
            return false;
        }
        let mw = (mi.rcMonitor.right - mi.rcMonitor.left).max(1);
        let mh = (mi.rcMonitor.bottom - mi.rcMonitor.top).max(1);
        let ww = wr.right - wr.left;
        let wh = wr.bottom - wr.top;
        ww >= mw - 20 && wh >= mh - 48
    }
}

/// Minimizes visible non-minimized windows belonging to background GPU-heavy PIDs on the same monitor
/// as `game_hwnd` (leaves dual-monitor helper windows untouched).
fn minimize_occluded_bg_windows(game_hwnd: HWND, bg_pids: &[u32], active_exe: &str) -> usize {
    if bg_pids.is_empty() {
        return 0;
    }
    struct Ctx<'a> {
        target_mon: HMONITOR,
        pids: &'a [u32],
        active_exe: &'a str,
        count: usize,
    }
    unsafe extern "system" fn enum_cb(hwnd: HWND, lp: LPARAM) -> i32 {
        let ctx = unsafe { &mut *(lp as *mut Ctx<'_>) };
        unsafe {
            if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
                return 1;
            }
            if !GetWindow(hwnd, GW_OWNER).is_null() {
                return 1;
            }
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            if ex & WS_EX_TOOLWINDOW != 0 {
                return 1;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if !ctx.pids.contains(&pid) {
                return 1;
            }
            if !ctx.active_exe.is_empty()
                && sleeper::process_exe_name(pid).as_deref() == Some(ctx.active_exe)
            {
                return 1;
            }
            if !ctx.target_mon.is_null() && MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) != ctx.target_mon {
                return 1;
            }
            let mut wr: RECT = std::mem::zeroed();
            if GetWindowRect(hwnd, &mut wr) != 0 && (wr.right - wr.left) >= 200 && (wr.bottom - wr.top) >= 120 {
                ShowWindow(hwnd, SW_MINIMIZE);
                ctx.count += 1;
            }
        }
        1
    }

    let target_mon = if game_hwnd.is_null() {
        null_mut()
    } else {
        unsafe { MonitorFromWindow(game_hwnd, MONITOR_DEFAULTTONEAREST) }
    };
    let mut ctx = Ctx { target_mon, pids: bg_pids, active_exe, count: 0 };
    unsafe { EnumWindows(Some(enum_cb), (&mut ctx as *mut Ctx<'_>) as LPARAM) };
    ctx.count
}

// ---------- Snapshot Building ----------

pub fn collect_snapshot(adapter: &VramAdapterInfo, session: &VramFocusSession, tracked: &HashMap<u32, SleepState>) -> VramSnapshot {
    let (dedicated_used_bytes, shared_used_bytes, per_pid) = sample_gpu_memory(adapter);
    let raw_procs = sleeper::list_processes(tracked);

    let mut entries = Vec::with_capacity(raw_procs.len());
    for p in raw_procs {
        let (ded, shd) = per_pid.get(&p.pid).copied().unwrap_or((0, 0));
        // Keep processes that actually touch GPU memory OR have noticeable RAM (>= 40 MB) OR are pinned/active target.
        let is_active = session.active_game_pid == Some(p.pid) || session.pinned_game.as_ref().is_some_and(|(id, _)| *id == p.pid);
        if ded == 0 && shd == 0 && p.ram_bytes < 40 * 1024 * 1024 && !is_active {
            continue;
        }
        let lower = p.name.to_ascii_lowercase();
        let role = if is_gpu_protected(&p.name, p.pid) {
            ProcGpuRole::Protected
        } else if session.pinned_game.as_ref().is_some_and(|(id, _)| *id == p.pid) {
            ProcGpuRole::TargetGame
        } else if session.active_game_pid == Some(p.pid) {
            ProcGpuRole::AutoGame
        } else if is_browser_exe(&lower) {
            ProcGpuRole::Browser
        } else if is_heavy_bg_exe(&lower) {
            ProcGpuRole::HeavyBackground
        } else {
            ProcGpuRole::Normal
        };

        let gpu_prio = if ded > 0 || is_active || session.demoted_gpu_pids.contains_key(&p.pid) {
            get_gpu_prio(p.pid)
        } else {
            None
        };

        entries.push(ProcessVramEntry {
            pid: p.pid,
            name: p.name,
            dedicated_bytes: ded,
            shared_bytes: shd,
            ram_bytes: p.ram_bytes,
            gpu_prio,
            role,
        });
    }

    entries.sort_by(|a, b| {
        b.dedicated_bytes
            .cmp(&a.dedicated_bytes)
            .then_with(|| b.shared_bytes.cmp(&a.shared_bytes))
            .then_with(|| b.ram_bytes.cmp(&a.ram_bytes))
    });

    VramSnapshot {
        adapter: adapter.clone(),
        dedicated_used_bytes,
        shared_used_bytes,
        elevated: is_elevated(),
        procs: entries,
    }
}

// ---------- Pure State Machine Decisions (Unit-Tested) ----------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FocusDecision {
    WakeBrowser(String),
    SwitchActiveGame { pid: u32, exe: String },
    ThrottleBackground,
    NoChange,
}

/// Pure transition rules for Dynamic VRAM Focus:
/// - Alt+Tab to a browser immediately wakes that browser.
/// - Opening/focusing a new game (when `auto_switch_game` is true) moves focus to it.
/// - Staying off browsers for >= 2s re-applies background GPU/Eco throttling.
pub fn decide_vram_focus_step(
    auto_switch_game: bool,
    pinned_game: Option<&(u32, String)>,
    current_active_pid: Option<u32>,
    fg_pid: u32,
    fg_exe: &str,
    fg_vram_bytes: u64,
    fg_fullscreen: bool,
    browser_awake_exe: Option<&str>,
    non_browser_elapsed_ms: u64,
) -> FocusDecision {
    let lower = fg_exe.to_ascii_lowercase();
    if is_browser_exe(&lower) {
        if browser_awake_exe != Some(lower.as_str()) {
            return FocusDecision::WakeBrowser(lower);
        }
        return FocusDecision::NoChange;
    }

    if auto_switch_game
        && fg_pid > 4
        && Some(fg_pid) != current_active_pid
        && is_game_candidate(&lower, fg_pid, fg_vram_bytes, fg_fullscreen)
    {
        return FocusDecision::SwitchActiveGame { pid: fg_pid, exe: fg_exe.to_string() };
    }

    if !auto_switch_game
        && let Some((pin_pid, pin_exe)) = pinned_game
        && current_active_pid != Some(*pin_pid)
    {
        return FocusDecision::SwitchActiveGame { pid: *pin_pid, exe: pin_exe.clone() };
    }

    if browser_awake_exe.is_some() && non_browser_elapsed_ms >= BG_RETHROTTLE_DEBOUNCE_MS {
        return FocusDecision::ThrottleBackground;
    }

    FocusDecision::NoChange
}

// ---------- Live Focus Execution & Reclaim ----------

fn promote_game(session: &mut VramFocusSession, pid: u32, exe: &str) {
    if session.active_game_pid == Some(pid) {
        return;
    }
    if let Some(old_pid) = session.active_game_pid.take() {
        restore_gpu_prio(old_pid, &mut session.saved_gpu_prio);
    }
    if let Some(old_cpu) = session.boosted_cpu_pid.take() {
        set_cpu_prio(old_cpu, NORMAL_PRIORITY_CLASS);
    }

    // Ensure target isn't in demoted map.
    session.demoted_gpu_pids.remove(&pid);
    let _ = set_gpu_prio(pid, D3DKMT_PRIO_HIGH, &mut session.saved_gpu_prio);
    if set_cpu_prio(pid, HIGH_PRIORITY_CLASS) {
        session.boosted_cpu_pid = Some(pid);
    }
    session.active_game_pid = Some(pid);
    session.active_game_name = exe.to_string();
    session.bg_minimized_once_for_fg = false;
}

fn demote_background_apps(
    session: &mut VramFocusSession,
    tracked: &mut HashMap<u32, SleepState>,
    awake_exe: Option<&str>,
    game_hwnd: HWND,
    allow_minimize: bool,
) -> (usize, usize) {
    let procs = sleeper::list_processes(tracked);
    let (_, _, per_pid) = sample_gpu_memory(&detect_primary_gpu());
    let mut throttled = 0usize;
    let mut bg_min_pids = Vec::new();

    for p in procs {
        if Some(p.pid) == session.active_game_pid || is_gpu_protected(&p.name, p.pid) {
            continue;
        }
        let lower = p.name.to_ascii_lowercase();
        if awake_exe == Some(lower.as_str()) {
            continue;
        }
        let vram = per_pid.get(&p.pid).map(|v| v.0).unwrap_or(0);
        let target_bg = is_browser_exe(&lower)
            || is_heavy_bg_exe(&lower)
            || (!is_game_candidate(&lower, p.pid, vram, false) && vram >= BACKGROUND_MINIMIZE_MIN_VRAM);
        if !target_bg {
            continue;
        }
        if !session.demoted_gpu_pids.contains_key(&p.pid) {
            let prio = if is_heavy_bg_exe(&lower) { D3DKMT_PRIO_IDLE } else { D3DKMT_PRIO_BELOW_NORMAL };
            let _ = set_gpu_prio(p.pid, prio, &mut session.saved_gpu_prio);
            let _ = sleeper::set_eco_mode(p.pid, true, tracked);
            session.demoted_gpu_pids.insert(p.pid, lower.clone());
            throttled += 1;
        }
        if allow_minimize && vram >= BACKGROUND_MINIMIZE_MIN_VRAM {
            bg_min_pids.push(p.pid);
        }
    }

    let minimized = if allow_minimize && !bg_min_pids.is_empty() && !session.bg_minimized_once_for_fg {
        session.bg_minimized_once_for_fg = true;
        minimize_occluded_bg_windows(game_hwnd, &bg_min_pids, awake_exe.unwrap_or(""))
    } else {
        0
    };
    (throttled, minimized)
}

fn wake_exe_for_alt_tab(session: &mut VramFocusSession, exe_lower: &str, tracked: &mut HashMap<u32, SleepState>) {
    let matching: Vec<u32> = session
        .demoted_gpu_pids
        .iter()
        .filter(|(_, name)| name.as_str() == exe_lower)
        .map(|(pid, _)| *pid)
        .collect();
    for pid in matching {
        restore_gpu_prio(pid, &mut session.saved_gpu_prio);
        if tracked.get(&pid).copied() == Some(SleepState::EcoMode) {
            let _ = sleeper::set_eco_mode(pid, false, tracked);
        }
        session.demoted_gpu_pids.remove(&pid);
    }
    session.browser_awake_exe = Some(exe_lower.to_string());
    session.non_browser_since_ms = None;
}

pub fn enable_vram_focus(session: &mut VramFocusSession, tracked: &mut HashMap<u32, SleepState>) {
    if session.active {
        return;
    }
    enable_admin_privileges();
    let _ = winrust_common::mem::purge_standby();

    let (fg_hwnd, fg_pid, fg_exe) = foreground_info();
    session.last_fg_pid = fg_pid;
    session.last_fg_exe = fg_exe.clone();
    session.non_browser_since_ms = None;
    session.browser_awake_exe = None;

    if let Some((pin_pid, ref pin_exe)) = session.pinned_game.clone() {
        promote_game(session, pin_pid, pin_exe);
    } else if !fg_exe.is_empty() && !is_browser_exe(&fg_exe) && !is_gpu_protected(&fg_exe, fg_pid) {
        promote_game(session, fg_pid, &fg_exe);
    }

    if session.pause_wallpaper {
        for p in sleeper::list_processes(tracked) {
            if p.name.eq_ignore_ascii_case("rs-wallpaper.exe")
                && p.state == SleepState::Running
                && sleeper::set_suspended(p.pid, true, &p.name, tracked).is_ok()
            {
                session.paused_wallpaper_pids.push(p.pid);
            }
        }
    }

    let awake = is_browser_exe(&fg_exe).then_some(fg_exe.as_str());
    if awake.is_some() {
        session.browser_awake_exe = Some(fg_exe.clone());
    }
    let game_hwnd = if session.active_game_pid == Some(fg_pid) { fg_hwnd } else { null_mut() };
    let (n, min_cnt) = demote_background_apps(session, tracked, awake, game_hwnd, session.auto_minimize_bg);
    session.active = true;
    session.status_note = if session.active_game_name.is_empty() {
        format!("VRAM Focus ACTIVE (Auto-Follow) — {n} BG GPU apps throttled, {min_cnt} minimized.")
    } else {
        format!("VRAM Focus ACTIVE -> {} ({n} BG GPU apps throttled, {min_cnt} minimized).", session.active_game_name)
    };
}

pub fn disable_vram_focus(session: &mut VramFocusSession, tracked: &mut HashMap<u32, SleepState>) {
    if !session.active {
        return;
    }
    if let Some(pid) = session.active_game_pid.take() {
        restore_gpu_prio(pid, &mut session.saved_gpu_prio);
    }
    session.active_game_name.clear();
    if let Some(pid) = session.boosted_cpu_pid.take() {
        set_cpu_prio(pid, NORMAL_PRIORITY_CLASS);
    }
    for (pid, _) in session.demoted_gpu_pids.drain() {
        restore_gpu_prio(pid, &mut session.saved_gpu_prio);
        if tracked.get(&pid).copied() == Some(SleepState::EcoMode) {
            let _ = sleeper::set_eco_mode(pid, false, tracked);
        }
    }
    for pid in session.paused_wallpaper_pids.drain(..) {
        if tracked.get(&pid).copied() == Some(SleepState::Suspended) {
            let _ = sleeper::set_suspended(pid, false, "", tracked);
        }
    }
    for pid in session.saved_gpu_prio.keys().copied().collect::<Vec<_>>() {
        restore_gpu_prio(pid, &mut session.saved_gpu_prio);
    }
    session.browser_awake_exe = None;
    session.non_browser_since_ms = None;
    session.bg_minimized_once_for_fg = false;
    session.active = false;
    session.status_note = "VRAM Focus OFF — all GPU priorities and wallpaper restored.".into();
}

/// One-shot background GPU reclaim + standby RAM purge without leaving monitor mode running.
pub fn reclaim_background_now(
    adapter: &VramAdapterInfo,
    exclude_game_pid: Option<u32>,
    tracked: &mut HashMap<u32, SleepState>,
) -> (usize, usize, u64) {
    enable_admin_privileges();
    let (_, _, per_pid) = sample_gpu_memory(adapter);
    let mut temp_saved = HashMap::new();
    let (fg_hwnd, fg_pid, fg_exe) = foreground_info();
    let mut count = 0usize;
    let mut min_pids = Vec::new();

    for p in sleeper::list_processes(tracked) {
        if Some(p.pid) == exclude_game_pid || is_gpu_protected(&p.name, p.pid) {
            continue;
        }
        let lower = p.name.to_ascii_lowercase();
        if lower == fg_exe && fg_pid > 4 {
            continue;
        }
        let vram = per_pid.get(&p.pid).map(|v| v.0).unwrap_or(0);
        if is_heavy_bg_exe(&lower) || (is_browser_exe(&lower) && vram >= BACKGROUND_MINIMIZE_MIN_VRAM) {
            let _ = set_gpu_prio(p.pid, D3DKMT_PRIO_BELOW_NORMAL, &mut temp_saved);
            if vram >= BACKGROUND_MINIMIZE_MIN_VRAM {
                min_pids.push(p.pid);
            }
            count += 1;
        }
    }
    let minimized = minimize_occluded_bg_windows(fg_hwnd, &min_pids, &fg_exe);
    let (_, freed_ram) = crate::booster::purge_standby_only();
    (count, minimized, freed_ram)
}

/// Synchronizes VRAM focus when the user Alt+Tabs to a browser or opens/switches to another game.
/// Returns `true` if focus or throttling state changed.
pub fn sync_vram_focus(
    session: &mut VramFocusSession,
    tracked: &mut HashMap<u32, SleepState>,
    cached_vram_by_pid: &HashMap<u32, u64>,
    now_tick_ms: u64,
) -> bool {
    if !session.active {
        return false;
    }

    // If pinned game or active game exited cleanly, release its tracking so another game can take over.
    if let Some(pid) = session.active_game_pid
        && sleeper::process_exe_name(pid).is_none()
    {
        session.active_game_pid = None;
        session.active_game_name.clear();
        session.boosted_cpu_pid = None;
        session.saved_gpu_prio.remove(&pid);
    }

    let (fg_hwnd, fg_pid, fg_exe) = foreground_info();
    let lower = fg_exe.to_ascii_lowercase();
    if is_browser_exe(&lower) {
        session.non_browser_since_ms = None;
    } else if session.non_browser_since_ms.is_none() {
        session.non_browser_since_ms = Some(now_tick_ms);
    }
    let elapsed_non_browser = session
        .non_browser_since_ms
        .map_or(0, |t0| now_tick_ms.saturating_sub(t0));

    let fg_vram = cached_vram_by_pid.get(&fg_pid).copied().unwrap_or(0);
    let fg_fs = is_window_fullscreen(fg_hwnd);
    let decision = decide_vram_focus_step(
        session.auto_switch_game,
        session.pinned_game.as_ref(),
        session.active_game_pid,
        fg_pid,
        &fg_exe,
        fg_vram,
        fg_fs,
        session.browser_awake_exe.as_deref(),
        elapsed_non_browser,
    );

    match decision {
        FocusDecision::WakeBrowser(exe) => {
            wake_exe_for_alt_tab(session, &exe, tracked);
            session.status_note = format!("Alt+Tab awake -> {exe} (tabs responsive); return to game to refocus VRAM.");
            true
        }
        FocusDecision::SwitchActiveGame { pid, exe } => {
            promote_game(session, pid, &exe);
            let _ = demote_background_apps(session, tracked, None, fg_hwnd, session.auto_minimize_bg);
            session.status_note = format!("Auto-switched VRAM focus -> {exe} (PID {pid}).");
            true
        }
        FocusDecision::ThrottleBackground => {
            session.browser_awake_exe = None;
            session.bg_minimized_once_for_fg = false;
            let game_hwnd = if session.active_game_pid == Some(fg_pid) { fg_hwnd } else { null_mut() };
            let (n, min_cnt) = demote_background_apps(session, tracked, None, game_hwnd, session.auto_minimize_bg);
            session.status_note = format!("Returned to {} — re-throttled {n} BG apps ({min_cnt} minimized).", if session.active_game_name.is_empty() { "game" } else { &session.active_game_name });
            true
        }
        FocusDecision::NoChange => false,
    }
}

pub fn now_ms() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pdh_gpu_instances_for_any_vendor() {
        assert_eq!(
            parse_gpu_mem_instance("pid_896_luid_0x00000000_0x0000cba3_phys_0"),
            Some((Some(896), (0x0000cba3, 0)))
        );
        assert_eq!(
            parse_gpu_mem_instance("luid_0x00000001_0x0001a2b3_phys_0"),
            Some((None, (0x0001a2b3, 1)))
        );
        assert_eq!(parse_gpu_mem_instance("invalid_instance"), None);
    }

    #[test]
    fn prefers_discrete_amd_or_nvidia_over_igpu() {
        let igpu = VramAdapterInfo {
            name: "AMD Radeon(TM) Graphics".into(),
            vendor_id: 0x1002,
            luid: (0x100, 0),
            dedicated_total_bytes: 512 << 20,
            shared_total_bytes: 16 << 30,
        };
        let dgpu = VramAdapterInfo {
            name: "AMD Radeon RX 7700 XT".into(),
            vendor_id: 0x1002,
            luid: (0x200, 0),
            dedicated_total_bytes: 12u64 << 30,
            shared_total_bytes: 16 << 30,
        };
        let picked = select_best_adapter(vec![igpu, dgpu.clone()]).unwrap();
        assert_eq!(picked, dgpu);
        assert_eq!(picked.vendor_label(), "AMD");
    }

    #[test]
    fn dynamic_vram_focus_switches_between_games_and_wakes_browser() {
        let pin = (1000, "pointblank.exe".to_string());
        // 1) Alt+Tab to Chrome wakes Chrome immediately
        assert_eq!(
            decide_vram_focus_step(true, Some(&pin), Some(1000), 2000, "chrome.exe", 450 << 20, true, None, 0),
            FocusDecision::WakeBrowser("chrome.exe".into())
        );
        // 2) Return to Game A: wait 2s debounce before re-throttling Chrome
        assert_eq!(
            decide_vram_focus_step(true, Some(&pin), Some(1000), 1000, "pointblank.exe", 900 << 20, true, Some("chrome.exe"), 500),
            FocusDecision::NoChange
        );
        assert_eq!(
            decide_vram_focus_step(true, Some(&pin), Some(1000), 1000, "pointblank.exe", 900 << 20, true, Some("chrome.exe"), 2100),
            FocusDecision::ThrottleBackground
        );
        // 3) Launch & focus Game B -> Auto-Follow smoothly moves focus to Game B
        assert_eq!(
            decide_vram_focus_step(true, Some(&pin), Some(1000), 3000, "gta5.exe", 4200 << 20, true, None, 3000),
            FocusDecision::SwitchActiveGame { pid: 3000, exe: "gta5.exe".into() }
        );
        // 4) Strict Target mode refuses switching to Game B, keeps Game A pinned
        assert_eq!(
            decide_vram_focus_step(false, Some(&pin), Some(1000), 3000, "gta5.exe", 4200 << 20, true, None, 3000),
            FocusDecision::NoChange
        );
    }
}
