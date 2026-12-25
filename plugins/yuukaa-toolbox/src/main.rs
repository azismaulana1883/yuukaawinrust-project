#![cfg_attr(not(test), windows_subsystem = "windows")]
//! Yuukaa Toolbox — Pure Rust Windows Control Center & Tweaks Utility.
//! Created by Azis Maulana (Yuukaa Developer).

mod drivers;

use std::{
    fs,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    ptr::{null, null_mut},
    sync::mpsc::{self, Receiver, Sender},
    thread,
};
use windows_sys::Win32::{
    Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::{Dwm::DwmSetWindowAttribute, Gdi::*},
    System::{
        Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
        LibraryLoader::GetModuleHandleW,
        Registry::{
            HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, REG_DWORD, REG_SZ,
            RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
        },
    },
    UI::{
        HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext},
        Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent},
        Shell::{IsUserAnAdmin, ShellExecuteW},
        WindowsAndMessaging::*,
    },
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const KEY_WOW64_64KEY_FLAG: u32 = 0x0100;
const WM_WORKER_DONE: u32 = WM_APP + 1;
const WM_MOUSELEAVE: u32 = 0x02A3;

// Dark-slate palette matching YuukaaGuard / YuukaaCleaner (BGR COLORREF).
const C_BG: COLORREF = 0x00181311;
const C_SURFACE: COLORREF = 0x00221B18;
const C_CARD: COLORREF = 0x00261F1B;
const C_HOVER: COLORREF = 0x00332924;
const C_SEL: COLORREF = 0x003D2B1F;
const C_BORDER: COLORREF = 0x0041352F;
const C_TEXT: COLORREF = 0x00EFE9E6;
const C_MUTED: COLORREF = 0x00A7938B;
const C_ACCENT: COLORREF = 0x00F6823B;
const C_GREEN: COLORREF = 0x005EC522;
const C_AMBER: COLORREF = 0x000B9EF5;
const C_RED: COLORREF = 0x004444EF;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Switches,
    Drivers,
    Apps,
    QuickInstall,
    About,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    TabSwitches,
    TabDrivers,
    TabApps,
    TabInstall,
    TabAbout,
    RestartAdmin,
    RefreshStatus,
    ToggleWindowsUpdate,
    ToggleWifiLocation,
    ToggleStaticUi,
    ToggleShellMode,
    ToggleUwpRuntime,
    ToggleDefender,
    ToggleTaskMgrIfeo,
    ToggleSearchMode,
    TogglePrinterBio,
    TogglePowerPlan,
    ToggleHibernation,
    DrvScanHardware,
    DrvCheckOnline,
    DrvTempWuInstall,
    DrvOpenVendorPage,
    DrvBackupOffline,
    DrvRestoreOffline,
    LaunchApp(usize),
    WingetInstall(usize),
}

struct HitBox {
    rect: RECT,
    action: Action,
}

struct AppEntry {
    name: &'static str,
    exe: &'static str,
    suite_folder: bool,
    desc: &'static str,
}

const APPS: &[AppEntry] = &[
    AppEntry {
        name: "Chrome-RS (Rust Browser)",
        exe: "chrome-rs.exe",
        suite_folder: false,
        desc: "Ultra-light Pure-Rust browser (~3 MB binary, ~35 MB RAM)",
    },
    AppEntry {
        name: "YuukaaCleaner",
        exe: "YuukaaCleaner.exe",
        suite_folder: true,
        desc: "RAM/VRAM focus, Game Boost, FPS overlay & defrag",
    },
    AppEntry {
        name: "YuukaaGuard",
        exe: "YuukaaGuard.exe",
        suite_folder: true,
        desc: "Heuristic + hash antivirus shield paired with Defender",
    },
    AppEntry {
        name: "YuukaaDiskHealth",
        exe: "YuukaaDiskHealth.exe",
        suite_folder: true,
        desc: "NVMe & SATA SSD S.M.A.R.T. health telemetry",
    },
    AppEntry {
        name: "YuukaaSnip",
        exe: "YuukaaSnip.exe",
        suite_folder: true,
        desc: "Lightweight instant screen capture tool",
    },
    AppEntry {
        name: "WinnYuuk Custom UI",
        exe: "WinnYuukUI.exe",
        suite_folder: true,
        desc: "Live video/scene wallpapers & desktop icons",
    },
    AppEntry {
        name: "Rust Explorer",
        exe: "rust-explorer.exe",
        suite_folder: false,
        desc: "Fast native multi-tab Win32 file manager",
    },
    AppEntry {
        name: "Task Manager (Rust)",
        exe: "Task manager.exe",
        suite_folder: false,
        desc: "Lightweight CPU/RAM/GPU/Disk monitor",
    },
    AppEntry {
        name: "WizTree (Rust)",
        exe: "wiztree.exe",
        suite_folder: false,
        desc: "High-speed MFT folder & disk space scanner",
    },
    AppEntry {
        name: "WinTools (Rust)",
        exe: "wintools.exe",
        suite_folder: false,
        desc: "Startup entries, services & system inspector",
    },
    AppEntry {
        name: "Rust Search",
        exe: "rs-launcher.exe",
        suite_folder: false,
        desc: "Instant Alt+Space local MFT file launcher",
    },
];

struct PkgEntry {
    title: &'static str,
    winget_id: &'static str,
    desc: &'static str,
}

const PACKAGES: &[PkgEntry] = &[
    PkgEntry {
        title: "VC++ 2015-2022 AIO (x64)",
        winget_id: "Microsoft.VCRedist.2015+.x64",
        desc: "Essential 64-bit runtime required by PC games & launchers",
    },
    PkgEntry {
        title: "VC++ 2015-2022 AIO (x86)",
        winget_id: "Microsoft.VCRedist.2015+.x86",
        desc: "Essential 32-bit runtime for legacy Win32 games & apps",
    },
    PkgEntry {
        title: "7-Zip File Archiver",
        winget_id: "7zip.7zip",
        desc: "Fast lossless archive manager (.7z, .zip, .rar, .iso)",
    },
    PkgEntry {
        title: "Google Chrome",
        winget_id: "Google.Chrome",
        desc: "Web browser installed cleanly without bundled extras",
    },
    PkgEntry {
        title: "Discord",
        winget_id: "Discord.Discord",
        desc: "Voice, overlay & community chat client",
    },
    PkgEntry {
        title: "Steam Client",
        winget_id: "Valve.Steam",
        desc: "PC game store & Proton/Steamworks runtime",
    },
];

const WU_TASKS: &[&str] = &[
    r"\Microsoft\Windows\WindowsUpdate\Scheduled Start",
    r"\Microsoft\Windows\UpdateOrchestrator\Schedule Scan",
    r"\Microsoft\Windows\UpdateOrchestrator\Schedule Scan Static Task",
    r"\Microsoft\Windows\UpdateOrchestrator\UpdateModelTask",
    r"\Microsoft\Windows\UpdateOrchestrator\USO_UxBroker",
    r"\Microsoft\Windows\WaaSMedic\PerformRemediation",
];

const UWP_SHELL_EXES: &[&str] = &[
    "ShellAppRuntime.exe",
    "StartMenuExperienceHost.exe",
    "ShellExperienceHost.exe",
    "CrossDeviceResume.exe",
    "Widgets.exe",
    "WidgetService.exe",
];

#[derive(Clone)]
struct SysStatus {
    is_admin: bool,
    wu_disabled: bool,
    wifi_location_on: bool,
    static_ui_on: bool,
    rust_shell_active: bool,
    uwp_blocked: bool,
    taskmgr_ifeo: bool,
    search_rust: bool,
    printer_bio_off: bool,
    high_perf_power: bool,
    hibernation_off: bool,
    defender_active: bool,
    tamper_protection_on: bool,
    guard_sigs: String,
    active_power_guid: String,
}

impl Default for SysStatus {
    fn default() -> Self {
        Self {
            is_admin: false,
            wu_disabled: false,
            wifi_location_on: true,
            static_ui_on: false,
            rust_shell_active: false,
            uwp_blocked: false,
            taskmgr_ifeo: false,
            search_rust: false,
            printer_bio_off: false,
            high_perf_power: false,
            hibernation_off: false,
            defender_active: true,
            tamper_protection_on: true,
            guard_sigs: "Checking...".into(),
            active_power_guid: String::new(),
        }
    }
}

struct WorkerResult {
    status: Option<SysStatus>,
    drivers: Option<drivers::DriverSnapshot>,
    message: String,
    busy_done: bool,
}

struct AppState {
    hwnd: HWND,
    dpi: u32,
    tab: Tab,
    busy: bool,
    status_line: String,
    sys: SysStatus,
    drivers: drivers::DriverSnapshot,
    hit_boxes: Vec<HitBox>,
    hover: Option<Action>,
    tx: Sender<WorkerResult>,
    rx: Receiver<WorkerResult>,
}

impl AppState {
    fn new(hwnd: HWND) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            hwnd,
            dpi: 96,
            tab: Tab::Switches,
            busy: false,
            status_line: "Ready — Created by Azis Maulana (Yuukaa Developer)".into(),
            sys: read_live_status(),
            drivers: drivers::DriverSnapshot::default(),
            hit_boxes: Vec::new(),
            hover: None,
            tx,
            rx,
        }
    }

    fn s(&self, px: i32) -> i32 {
        (px * self.dpi as i32 + 48) / 96
    }

    fn poll_worker(&mut self) {
        while let Ok(res) = self.rx.try_recv() {
            if let Some(st) = res.status {
                self.sys = st;
            }
            if let Some(drv) = res.drivers {
                self.drivers = drv;
            }
            if !res.message.is_empty() {
                self.status_line = res.message;
            }
            if res.busy_done {
                self.busy = false;
            }
        }
    }

    fn run_bg<F>(&mut self, busy_msg: &str, task: F)
    where
        F: FnOnce() -> Result<String, String> + Send + 'static,
    {
        self.run_bg_drv(busy_msg, move || task().map(|m| (m, None)));
    }

    fn run_bg_drv<F>(&mut self, busy_msg: &str, task: F)
    where
        F: FnOnce() -> Result<(String, Option<drivers::DriverSnapshot>), String> + Send + 'static,
    {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status_line = busy_msg.to_string();
        let tx = self.tx.clone();
        let hwnd = self.hwnd as isize;
        thread::spawn(move || {
            let (msg, drv) = match task() {
                Ok((m, d)) => (m, d),
                Err(e) => (format!("Error: {e}"), None),
            };
            let st = read_live_status();
            let _ = tx.send(WorkerResult {
                status: Some(st),
                drivers: drv,
                message: msg,
                busy_done: true,
            });
            unsafe { PostMessageW(hwnd as HWND, WM_WORKER_DONE, 0, 0) };
        });
    }

    fn trigger(&mut self, act: Action) {
        match act {
            Action::TabSwitches => self.tab = Tab::Switches,
            Action::TabDrivers => {
                self.tab = Tab::Drivers;
                if self.drivers.system_model.is_empty() && !self.busy {
                    self.run_bg_drv("Scanning GPU, CPU, laptop model & missing PnP drivers...", || {
                        let snap = drivers::scan_hardware_snapshot()?;
                        let msg = if snap.has_basic_display_warn {
                            "WARNING: Microsoft Basic Display Adapter detected — install GPU driver!".into()
                        } else {
                            format!("Hardware scan ready: {} ({} GPU, {} error devices).", snap.system_model, snap.gpus.len(), snap.problems.len())
                        };
                        Ok((msg, Some(snap)))
                    });
                }
            }
            Action::TabApps => self.tab = Tab::Apps,
            Action::TabInstall => self.tab = Tab::QuickInstall,
            Action::TabAbout => self.tab = Tab::About,
            Action::RestartAdmin => {
                if relaunch_as_admin(self.hwnd) {
                    unsafe { PostQuitMessage(0) };
                } else {
                    self.status_line = "UAC elevation cancelled by user.".into();
                }
            }
            Action::RefreshStatus => {
                self.run_bg("Refreshing Windows & Yuukaa status...", || {
                    Ok("System state refreshed.".into())
                });
            }
            Action::ToggleWindowsUpdate => {
                if !self.sys.is_admin {
                    self.status_line = "Windows Update switch requires Administrator — click 'Run as Admin' above.".into();
                    return;
                }
                let currently_disabled = self.sys.wu_disabled;
                self.run_bg("Updating Windows Update services & policies...", move || {
                    set_windows_update_enabled(currently_disabled)
                });
            }
            Action::ToggleWifiLocation => {
                if !self.sys.is_admin {
                    self.status_line = "Wi-Fi & Location switch requires Administrator — click 'Run as Admin' above.".into();
                    return;
                }
                let want_on = !self.sys.wifi_location_on;
                self.run_bg("Updating Wi-Fi, WLAN & Location permissions...", move || {
                    set_wifi_location_enabled(want_on)
                });
            }
            Action::ToggleStaticUi => {
                let want_static = !self.sys.static_ui_on;
                self.run_bg("Applying Windows & WinRust Static UI settings...", move || {
                    set_static_ui_enabled(want_static)
                });
            }
            Action::ToggleShellMode => {
                if !self.sys.is_admin {
                    self.status_line = "Permanent Rust Shell switch requires Administrator — click 'Run as Admin'.".into();
                    return;
                }
                let want_rust = !self.sys.rust_shell_active;
                self.run_bg("Switching permanent Windows shell mode...", move || {
                    set_permanent_rust_shell(want_rust)
                });
            }
            Action::ToggleUwpRuntime => {
                if !self.sys.is_admin {
                    self.status_line = "UWP / Store Runtime switch requires Administrator — click 'Run as Admin'.".into();
                    return;
                }
                let allow_uwp = self.sys.uwp_blocked;
                self.run_bg("Updating UWP ShellAppRuntime state...", move || {
                    set_uwp_runtime_enabled(allow_uwp)
                });
            }
            Action::ToggleDefender => {
                if !self.sys.is_admin {
                    self.status_line = "Windows Defender switch requires Administrator — click 'Run as Admin'.".into();
                    return;
                }
                let disable = self.sys.defender_active;
                if disable {
                    let msg = wide(
                        "Yakin ingin menonaktifkan Windows Defender untuk menghemat ~150-250 MB RAM?\n\n\
                        Pastikan Anda menggunakan YuukaaGuard atau antivirus lain.\n\
                        Jika Tamper Protection masih aktif, matikan dulu di Windows Security."
                    );
                    let cap = wide("Yuukaa Toolbox — Konfirmasi Defender");
                    let ans = unsafe {
                        MessageBoxW(
                            self.hwnd,
                            msg.as_ptr(),
                            cap.as_ptr(),
                            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
                        )
                    };
                    if ans != IDYES {
                        self.status_line = "Defender disable cancelled — protection stays active.".into();
                        return;
                    }
                }
                self.run_bg("Updating Windows Defender configuration...", move || {
                    set_defender_enabled(!disable)
                });
            }
            Action::ToggleTaskMgrIfeo => {
                if !self.sys.is_admin {
                    self.status_line = "Task Manager IFEO switch requires Administrator — click 'Run as Admin'.".into();
                    return;
                }
                let enable_rust = !self.sys.taskmgr_ifeo;
                self.run_bg("Updating Task Manager IFEO debugger...", move || {
                    set_taskmgr_ifeo(enable_rust)
                });
            }
            Action::ToggleSearchMode => {
                if !self.sys.is_admin {
                    self.status_line = "SearchHost IFEO switch requires Administrator — click 'Run as Admin'.".into();
                    return;
                }
                let enable_rust = !self.sys.search_rust;
                self.run_bg("Updating Search replacement settings...", move || {
                    set_search_replacement(enable_rust)
                });
            }
            Action::TogglePrinterBio => {
                if !self.sys.is_admin {
                    self.status_line = "Printer & Biometric service switch requires Administrator — click 'Run as Admin'.".into();
                    return;
                }
                let enable = self.sys.printer_bio_off;
                self.run_bg("Updating Spooler & WbioSrvc services...", move || {
                    set_printer_bio_enabled(enable)
                });
            }
            Action::TogglePowerPlan => {
                let to_high_perf = !self.sys.high_perf_power;
                self.run_bg("Switching Windows power plan...", move || {
                    set_power_plan(to_high_perf)
                });
            }
            Action::ToggleHibernation => {
                if !self.sys.is_admin {
                    self.status_line = "Hibernation toggle requires Administrator — click 'Run as Admin'.".into();
                    return;
                }
                let enable_hiber = self.sys.hibernation_off;
                self.run_bg("Updating hiberfil.sys configuration...", move || {
                    set_hibernation(enable_hiber)
                });
            }
            Action::DrvScanHardware => {
                self.run_bg_drv("Scanning GPU, CPU, laptop model & missing PnP drivers...", || {
                    let snap = drivers::scan_hardware_snapshot()?;
                    let msg = if snap.has_basic_display_warn {
                        "WARNING: Microsoft Basic Display Adapter detected — install GPU driver!".into()
                    } else {
                        format!("Detected {} — {} GPU adapter(s), {} error device(s).", snap.system_model, snap.gpus.len(), snap.problems.len())
                    };
                    Ok((msg, Some(snap)))
                });
            }
            Action::DrvCheckOnline => {
                let mut cur = self.drivers.clone();
                self.run_bg_drv("Checking Microsoft Update Catalog & vendor info online...", move || {
                    if cur.system_model.is_empty() {
                        cur = drivers::scan_hardware_snapshot()?;
                    }
                    let hits = drivers::enrich_online_catalog(&mut cur);
                    let msg = if hits > 0 {
                        format!("Online catalog lookup matched {hits} WHQL driver entry/entries.")
                    } else {
                        "No exact Microsoft Catalog match — click Vendor Page or Temp-WU Install.".into()
                    };
                    Ok((msg, Some(cur)))
                });
            }
            Action::DrvTempWuInstall => {
                if !self.sys.is_admin {
                    self.status_line = "Temp-WU driver install requires Administrator — click 'Run as Admin' above.".into();
                    return;
                }
                let relock = self.sys.wu_disabled;
                self.run_bg_drv("Temporarily unlocking Windows Update for WHQL Driver scan & install...", move || {
                    let res_msg = drivers::temp_wu_install_drivers(relock)?;
                    let snap = drivers::scan_hardware_snapshot().ok();
                    Ok((res_msg, snap))
                });
            }
            Action::DrvOpenVendorPage => {
                let url = drivers::best_vendor_url(&self.drivers);
                match open_url_shell(&url) {
                    Ok(()) => self.status_line = format!("Opened official driver lookup: {url}"),
                    Err(e) => self.status_line = format!("Failed to open browser: {e}"),
                }
            }
            Action::DrvBackupOffline => {
                if !self.sys.is_admin {
                    self.status_line = "Driver export (dism) requires Administrator — click 'Run as Admin' above.".into();
                    return;
                }
                let mut cur = self.drivers.clone();
                self.run_bg_drv("Exporting installed 3rd-party .inf drivers to C:\\YuukaaDriversBackup...", move || {
                    let msg = drivers::backup_drivers_offline()?;
                    cur.backup_inf_count = drivers::count_backup_infs();
                    Ok((msg, Some(cur)))
                });
            }
            Action::DrvRestoreOffline => {
                if !self.sys.is_admin {
                    self.status_line = "Offline driver install (pnputil) requires Administrator — click 'Run as Admin' above.".into();
                    return;
                }
                self.run_bg_drv("Installing drivers from C:\\YuukaaDriversBackup...", || {
                    let msg = drivers::restore_drivers_offline()?;
                    let snap = drivers::scan_hardware_snapshot().ok();
                    Ok((msg, snap))
                });
            }
            Action::LaunchApp(idx) => {
                if let Some(app) = APPS.get(idx) {
                    if let Some(path) = resolve_tool_path(app.exe, app.suite_folder) {
                        match shell_open_path(&path) {
                            Ok(()) => self.status_line = format!("Launched {}", app.name),
                            Err(e) => self.status_line = format!("Failed to start {}: {e}", app.name),
                        }
                    } else {
                        self.status_line = format!("{} ({}) was not found on this machine.", app.name, app.exe);
                    }
                }
            }
            Action::WingetInstall(idx) => {
                if let Some(pkg) = PACKAGES.get(idx) {
                    let cmd = format!(
                        "title Installing {} && winget install --id {} --exact --accept-package-agreements --accept-source-agreements & pause",
                        pkg.title, pkg.winget_id
                    );
                    match Command::new("cmd.exe").args(["/c", &cmd]).spawn() {
                        Ok(_) => self.status_line = format!("Started winget installer console for {}.", pkg.title),
                        Err(e) => self.status_line = format!("Could not launch winget for {}: {e}", pkg.title),
                    }
                }
            }
        }
        unsafe { InvalidateRect(self.hwnd, null(), 0) };
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn is_64bit_os_with_env(has_program_w6432: bool) -> bool {
    cfg!(target_pointer_width = "64") || has_program_w6432
}

fn is_64bit_os() -> bool {
    is_64bit_os_with_env(std::env::var_os("ProgramW6432").is_some())
}

fn needs_wow64_reg64_flag() -> bool {
    cfg!(target_pointer_width = "32") && is_64bit_os()
}

fn run_cmd_hidden(exe: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(exe)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("{exe}: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if out.status.success() {
        Ok(if stdout.is_empty() { stderr } else { stdout })
    } else {
        Err(if stderr.is_empty() { stdout } else { stderr })
    }
}

fn reg_args_with_arch<'a>(base_args: &[&'a str], wow64_reg64: bool) -> Vec<&'a str> {
    let mut out = base_args.to_vec();
    if wow64_reg64 && !out.contains(&"/reg:64") {
        out.push("/reg:64");
    }
    out
}

fn run_reg(args: &[&str]) -> Result<String, String> {
    let final_args = reg_args_with_arch(args, needs_wow64_reg64_flag());
    run_cmd_hidden("reg", &final_args)
}

fn reg_query_dword(root: HKEY, subkey: &str, value: &str) -> Option<u32> {
    let sk = wide(subkey);
    let val = wide(value);
    let mut hkey: HKEY = null_mut();
    let access = KEY_READ | if is_64bit_os() { KEY_WOW64_64KEY_FLAG } else { 0 };
    unsafe {
        if RegOpenKeyExW(root, sk.as_ptr(), 0, access, &mut hkey) != 0 {
            return None;
        }
        let mut dtype: u32 = 0;
        let mut data: u32 = 0;
        let mut sz: u32 = 4;
        let rc = RegQueryValueExW(
            hkey,
            val.as_ptr(),
            null_mut(),
            &mut dtype,
            (&mut data as *mut u32).cast::<u8>(),
            &mut sz,
        );
        RegCloseKey(hkey);
        if rc == 0 && dtype == REG_DWORD {
            Some(data)
        } else {
            None
        }
    }
}

fn reg_query_sz(root: HKEY, subkey: &str, value: &str) -> Option<String> {
    let sk = wide(subkey);
    let val = wide(value);
    let mut hkey: HKEY = null_mut();
    let access = KEY_READ | if is_64bit_os() { KEY_WOW64_64KEY_FLAG } else { 0 };
    unsafe {
        if RegOpenKeyExW(root, sk.as_ptr(), 0, access, &mut hkey) != 0 {
            return None;
        }
        let mut dtype: u32 = 0;
        let mut buf = [0u16; 512];
        let mut sz: u32 = (buf.len() * 2) as u32;
        let rc = RegQueryValueExW(
            hkey,
            val.as_ptr(),
            null_mut(),
            &mut dtype,
            buf.as_mut_ptr().cast::<u8>(),
            &mut sz,
        );
        RegCloseKey(hkey);
        if rc == 0 && dtype == REG_SZ {
            let chars = (sz as usize / 2).min(buf.len());
            let end = buf[..chars].iter().position(|&c| c == 0).unwrap_or(chars);
            Some(String::from_utf16_lossy(&buf[..end]))
        } else {
            None
        }
    }
}

fn parse_power_plan_guid(powercfg_output: &str) -> Option<String> {
    for word in powercfg_output.split_whitespace() {
        let trimmed = word.trim_matches(|c: char| c == '(' || c == ')');
        if trimmed.len() == 36 && trimmed.chars().filter(|&c| c == '-').count() == 4 {
            return Some(trimmed.to_ascii_lowercase());
        }
    }
    None
}

fn wu_disabled_from_state(wuauserv_start: Option<u32>, uso_start: Option<u32>, no_auto_update: Option<u32>) -> bool {
    wuauserv_start == Some(4) || (uso_start == Some(4) && no_auto_update == Some(1))
}

fn is_topbar_process_running() -> bool {
    run_cmd_hidden("tasklist", &["/FI", "IMAGENAME eq topbar.exe", "/NH"])
        .map(|s| s.to_ascii_lowercase().contains("topbar.exe"))
        .unwrap_or(false)
}

fn read_guard_sig_summary() -> String {
    let meta = Path::new(r"C:\ProgramData\YuukaaGuard\db\yuukaadb.meta");
    if let Ok(txt) = fs::read_to_string(meta) {
        for line in txt.lines() {
            if let Some((k, v)) = line.split_once('=')
                && k.trim().eq_ignore_ascii_case("total")
            {
                return format!("{} sigs cached", v.trim());
            }
        }
        return "Local DB Ready".into();
    }
    if Path::new(r"C:\ProgramData\YuukaaGuard\db\yuukaadb.bin").exists() {
        return "DB Loaded".into();
    }
    "Built-in + Sync in YuukaaGuard".into()
}

fn read_live_status() -> SysStatus {
    let is_admin = unsafe { IsUserAnAdmin() != 0 };
    let wu_start = reg_query_dword(
        HKEY_LOCAL_MACHINE,
        r"SYSTEM\CurrentControlSet\Services\wuauserv",
        "Start",
    );
    let uso_start = reg_query_dword(
        HKEY_LOCAL_MACHINE,
        r"SYSTEM\CurrentControlSet\Services\UsoSvc",
        "Start",
    );
    let no_auto = reg_query_dword(
        HKEY_LOCAL_MACHINE,
        r"SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate\AU",
        "NoAutoUpdate",
    );
    let wu_disabled = wu_disabled_from_state(wu_start, uso_start, no_auto);

    let winlogon_shell = reg_query_sz(
        HKEY_LOCAL_MACHINE,
        r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon",
        "Shell",
    )
    .unwrap_or_default();
    let rust_shell_active = winlogon_shell.to_ascii_lowercase().contains("rs-shell.exe")
        || (is_topbar_process_running()
            && reg_query_sz(
                HKEY_LOCAL_MACHINE,
                r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\explorer.exe",
                "Debugger",
            )
            .is_some());
    let uwp_blocked = reg_query_sz(
        HKEY_LOCAL_MACHINE,
        r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\ShellAppRuntime.exe",
        "Debugger",
    )
    .is_some();
    let taskmgr_ifeo = reg_query_sz(
        HKEY_LOCAL_MACHINE,
        r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\taskmgr.exe",
        "Debugger",
    )
    .is_some_and(|v| {
        let low = v.to_ascii_lowercase();
        low.contains("task manager.exe") || low.contains("rtaskmgr-win32.exe")
    });
    let search_rust = reg_query_sz(
        HKEY_LOCAL_MACHINE,
        r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\SearchHost.exe",
        "Debugger",
    )
    .is_some();
    let spooler_off = reg_query_dword(
        HKEY_LOCAL_MACHINE,
        r"SYSTEM\CurrentControlSet\Services\Spooler",
        "Start",
    ) == Some(4);
    let wbio_off = reg_query_dword(
        HKEY_LOCAL_MACHINE,
        r"SYSTEM\CurrentControlSet\Services\WbioSrvc",
        "Start",
    ) == Some(4);
    let printer_bio_off = spooler_off && wbio_off;

    let power_out = run_cmd_hidden("powercfg", &["/getactivescheme"]).unwrap_or_default();
    let guid = parse_power_plan_guid(&power_out).unwrap_or_default();
    let high_perf_power = guid == "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c"
        || power_out.to_ascii_lowercase().contains("high performance")
        || power_out.to_ascii_lowercase().contains("ultimate");

    let hibernation_off = !Path::new(r"C:\hiberfil.sys").exists();
    let defender_start = reg_query_dword(
        HKEY_LOCAL_MACHINE,
        r"SYSTEM\CurrentControlSet\Services\WinDefend",
        "Start",
    );
    let defender_policy_off = reg_query_dword(
        HKEY_LOCAL_MACHINE,
        r"SOFTWARE\Policies\Microsoft\Windows Defender",
        "DisableAntiSpyware",
    ) == Some(1);
    let defender_active = defender_start != Some(4) && !defender_policy_off;
    let tamper_protection_on = reg_query_dword(
        HKEY_LOCAL_MACHINE,
        r"SOFTWARE\Microsoft\Windows Defender\Features",
        "TamperProtection",
    )
    .is_some_and(|v| v == 5 || v == 1);

    let lfsvc_start = reg_query_dword(
        HKEY_LOCAL_MACHINE,
        r"SYSTEM\CurrentControlSet\Services\lfsvc",
        "Start",
    );
    let wlan_start = reg_query_dword(
        HKEY_LOCAL_MACHINE,
        r"SYSTEM\CurrentControlSet\Services\WlanSvc",
        "Start",
    );
    let loc_val = reg_query_sz(
        HKEY_CURRENT_USER,
        r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\location",
        "Value",
    );
    let loc_np = reg_query_sz(
        HKEY_CURRENT_USER,
        r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\location\NonPackaged",
        "Value",
    );
    let wifi_location_on = lfsvc_start != Some(4)
        && wlan_start != Some(4)
        && loc_val.as_deref().is_some_and(|v| v.eq_ignore_ascii_case("Allow"))
        && loc_np.as_deref().is_some_and(|v| v.eq_ignore_ascii_case("Allow"));

    let drag_full = reg_query_sz(HKEY_CURRENT_USER, r"Control Panel\Desktop", "DragFullWindows");
    let min_anim = reg_query_sz(HKEY_CURRENT_USER, r"Control Panel\Desktop\WindowMetrics", "MinAnimate");
    let transp = reg_query_dword(
        HKEY_CURRENT_USER,
        r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
        "EnableTransparency",
    );
    let override_txt = std::env::var_os("ProgramData")
        .map(|p| PathBuf::from(p).join("WinRust").join("static-ui.txt"))
        .and_then(|p| fs::read_to_string(p).ok());
    let static_ui_on = static_ui_from_state(
        drag_full.as_deref(),
        min_anim.as_deref(),
        transp,
        override_txt.as_deref(),
    );

    SysStatus {
        is_admin,
        wu_disabled,
        wifi_location_on,
        static_ui_on,
        rust_shell_active,
        uwp_blocked,
        taskmgr_ifeo,
        search_rust,
        printer_bio_off,
        high_perf_power,
        hibernation_off,
        defender_active,
        tamper_protection_on,
        guard_sigs: read_guard_sig_summary(),
        active_power_guid: guid,
    }
}

fn push_program_roots(candidates: &mut Vec<PathBuf>, pf_root: &Path, suite_folder: bool, names: &[&str]) {
    let subdirs: &[&str] = if suite_folder {
        &["YuukaaSuite", "WinnYuuk Custom UI", "WinRust"]
    } else {
        &[
            "topbar",
            "rust-explorer",
            "rtaskmgr",
            "rs-search",
            "rust-settings",
            "wintools",
            "photoview",
            "winrust-disk",
            "WinRust",
            "YuukaaSuite",
        ]
    };
    for sub in subdirs {
        for n in names {
            candidates.push(pf_root.join(sub).join(n));
        }
    }
}

fn resolve_tool_path_with_roots(exe: &str, suite_folder: bool, exe_dir: Option<&Path>) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    let names: &[&str] = if exe.eq_ignore_ascii_case("Task manager.exe") {
        &["rtaskmgr-win32.exe", "Task manager.exe"]
    } else {
        std::slice::from_ref(&exe)
    };
    if let Some(dir) = exe_dir {
        for n in names {
            candidates.push(dir.join(n));
        }
        if let Some(parent) = dir.parent() {
            for sub in [
                "YuukaaSuite",
                "WinnYuuk Custom UI",
                "topbar",
                "rust-explorer",
                "rtaskmgr",
                "rs-search",
                "rust-settings",
                "wintools",
                "photoview",
                "winrust-disk",
                "WinRust",
                "yuukaa",
                "winrust",
            ] {
                for n in names {
                    candidates.push(parent.join(sub).join(n));
                }
            }
        }
    }

    if let Some(pw64) = std::env::var_os("ProgramW6432") {
        push_program_roots(&mut candidates, Path::new(&pw64), suite_folder, names);
    }
    if let Some(pf) = std::env::var_os("ProgramFiles") {
        push_program_roots(&mut candidates, Path::new(&pf), suite_folder, names);
    }
    push_program_roots(&mut candidates, Path::new(r"C:\Program Files"), suite_folder, names);
    push_program_roots(&mut candidates, Path::new(r"C:\Program Files (x86)"), suite_folder, names);

    if suite_folder {
        for n in names {
            candidates.push(Path::new(r"G:\windows-rust-iso\payload\yuukaa").join(n));
        }
    } else {
        for n in names {
            candidates.push(Path::new(r"G:\windows-rust-iso\payload\winrust").join(n));
        }
    }

    candidates.into_iter().find(|p| p.is_file())
}

fn resolve_tool_path(exe: &str, suite_folder: bool) -> Option<PathBuf> {
    let self_exe = std::env::current_exe().ok();
    let self_dir = self_exe.as_deref().and_then(Path::parent);
    resolve_tool_path_with_roots(exe, suite_folder, self_dir)
}

fn shell_open(target: &str) -> Result<(), String> {
    let op = wide("open");
    let tgt = wide(target);
    let rc = unsafe { ShellExecuteW(null_mut(), op.as_ptr(), tgt.as_ptr(), null(), null(), SW_SHOWNORMAL) as isize };
    if rc > 32 {
        Ok(())
    } else {
        Err(format!("ShellExecute error {rc}"))
    }
}

fn shell_open_path(path: &Path) -> Result<(), String> {
    shell_open(&path.to_string_lossy())
}

fn relaunch_as_admin(hwnd: HWND) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let verb = wide("runas");
    let file = wide(&exe.to_string_lossy());
    let rc = unsafe { ShellExecuteW(hwnd, verb.as_ptr(), file.as_ptr(), null(), null(), SW_SHOWNORMAL) as isize };
    rc > 32
}

fn set_windows_update_enabled(enable: bool) -> Result<String, String> {
    if enable {
        run_reg(&[
            "add", r"HKLM\SYSTEM\CurrentControlSet\Services\wuauserv",
            "/v", "Start", "/t", "REG_DWORD", "/d", "3", "/f",
        ])?;
        run_reg(&[
            "add", r"HKLM\SYSTEM\CurrentControlSet\Services\UsoSvc",
            "/v", "Start", "/t", "REG_DWORD", "/d", "2", "/f",
        ])?;
        let _ = run_reg(&[
            "add", r"HKLM\SYSTEM\CurrentControlSet\Services\DoSvc",
            "/v", "Start", "/t", "REG_DWORD", "/d", "2", "/f",
        ]);
        let _ = run_reg(&[
            "add", r"HKLM\SYSTEM\CurrentControlSet\Services\WaaSMedicSvc",
            "/v", "Start", "/t", "REG_DWORD", "/d", "3", "/f",
        ]);
        let _ = run_reg(&["delete", r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate", "/f"]);
        for &tn in WU_TASKS {
            let _ = run_cmd_hidden("schtasks", &["/Change", "/TN", tn, "/Enable"]);
        }
        let _ = run_cmd_hidden("sc", &["start", "wuauserv"]);
        let _ = run_cmd_hidden("sc", &["start", "UsoSvc"]);
        Ok("Windows Update ENABLED — services, policies & scheduled tasks restored.".into())
    } else {
        let _ = run_cmd_hidden("sc", &["stop", "wuauserv"]);
        let _ = run_cmd_hidden("sc", &["stop", "UsoSvc"]);
        let _ = run_cmd_hidden("sc", &["stop", "DoSvc"]);
        run_reg(&[
            "add", r"HKLM\SYSTEM\CurrentControlSet\Services\wuauserv",
            "/v", "Start", "/t", "REG_DWORD", "/d", "4", "/f",
        ])?;
        run_reg(&[
            "add", r"HKLM\SYSTEM\CurrentControlSet\Services\UsoSvc",
            "/v", "Start", "/t", "REG_DWORD", "/d", "4", "/f",
        ])?;
        let _ = run_reg(&[
            "add", r"HKLM\SYSTEM\CurrentControlSet\Services\DoSvc",
            "/v", "Start", "/t", "REG_DWORD", "/d", "4", "/f",
        ]);
        let medic_ok = run_reg(&[
            "add", r"HKLM\SYSTEM\CurrentControlSet\Services\WaaSMedicSvc",
            "/v", "Start", "/t", "REG_DWORD", "/d", "4", "/f",
        ])
        .is_ok();
        for (val, data) in [
            ("SetDisableUXWUAccess", "1"),
            ("DisableWindowsUpdateAccess", "1"),
            ("ExcludeWUDriversInQualityUpdate", "1"),
            ("DoNotConnectToWindowsUpdateInternetLocations", "1"),
        ] {
            run_reg(&[
                "add", r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate",
                "/v", val, "/t", "REG_DWORD", "/d", data, "/f",
            ])?;
        }
        for (val, data) in [("NoAutoUpdate", "1"), ("AUOptions", "1")] {
            run_reg(&[
                "add", r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate\AU",
                "/v", val, "/t", "REG_DWORD", "/d", data, "/f",
            ])?;
        }
        for &tn in WU_TASKS {
            let _ = run_cmd_hidden("schtasks", &["/Change", "/TN", tn, "/Disable"]);
        }
        if medic_ok {
            Ok("Windows Update PERMANENTLY LOCKED (services, DeliveryOpt, policies & tasks).".into())
        } else {
            Ok("Windows Update LOCKED (wuauserv, UsoSvc, DoSvc + policies & tasks).".into())
        }
    }
}

fn set_permanent_rust_shell(enable_rust: bool) -> Result<String, String> {
    let winlogon = r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon";
    let ex_ifeo = r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\explorer.exe";
    if enable_rust {
        let topbar = resolve_tool_path("topbar.exe", false)
            .ok_or_else(|| "topbar.exe not found on this PC.".to_string())?;
        let sh = resolve_tool_path("rs-shell.exe", false)
            .ok_or_else(|| "rs-shell.exe not found on this PC.".to_string())?;
        let fm = resolve_tool_path("rust-explorer.exe", false)
            .ok_or_else(|| "rust-explorer.exe not found on this PC.".to_string())?;

        run_reg(&[
            "add", winlogon, "/v", "Shell", "/t", "REG_SZ",
            "/d", &format!("\"{}\"", sh.display()), "/f",
        ])?;
        let _ = run_reg(&["add", winlogon, "/v", "AutoRestartShell", "/t", "REG_DWORD", "/d", "0", "/f"]);

        if let Some(shim) = resolve_tool_path("rs-explorer-shim.exe", false) {
            run_reg(&[
                "add", ex_ifeo, "/v", "Debugger", "/t", "REG_SZ",
                "/d", &format!("\"{}\"", shim.display()), "/f",
            ])?;
        }
        for cls in ["Directory", "Folder", "Drive"] {
            let c = format!(r"HKLM\SOFTWARE\Classes\{cls}\shell\open\command");
            let _ = run_reg(&["add", &c, "/ve", "/t", "REG_SZ", "/d", &format!("\"{}\" \"%1\"", fm.display()), "/f"]);
            let _ = run_reg(&["add", &c, "/v", "DelegateExecute", "/t", "REG_SZ", "/d", "", "/f"]);
        }
        let _ = run_cmd_hidden("reg", &[
            "add", r"HKCU\Software\rs-shell", "/v", "ReplaceExplorer", "/t", "REG_DWORD", "/d", "1", "/f",
        ]);
        let _ = run_cmd_hidden(topbar.to_string_lossy().as_ref(), &["--restore"]);
        let _ = run_cmd_hidden("taskkill", &["/IM", "explorer.exe", "/F"]);
        if let Some(reshell) = resolve_tool_path("reshell.exe", false) {
            let _ = Command::new(&reshell).spawn();
        }
        let _ = Command::new(&sh).spawn();
        Ok("Permanent Rust Shell ON (Winlogon\\Shell = rs-shell + Explorer IFEO active).".into())
    } else {
        run_reg(&["add", winlogon, "/v", "Shell", "/t", "REG_SZ", "/d", "explorer.exe", "/f"])?;
        let _ = run_reg(&["add", winlogon, "/v", "AutoRestartShell", "/t", "REG_DWORD", "/d", "1", "/f"]);
        let _ = run_reg(&["delete", ex_ifeo, "/v", "Debugger", "/f"]);
        if let Some(topbar) = resolve_tool_path("topbar.exe", false) {
            let _ = run_cmd_hidden(topbar.to_string_lossy().as_ref(), &["--restore"]);
        }
        let _ = run_cmd_hidden("taskkill", &["/IM", "rs-shell.exe", "/T", "/F"]);
        let _ = run_cmd_hidden("taskkill", &["/IM", "reshell.exe", "/T", "/F"]);
        let _ = run_cmd_hidden("taskkill", &["/IM", "topbar.exe", "/T", "/F"]);
        let _ = run_cmd_hidden("reg", &[
            "add", r"HKCU\Software\rs-shell", "/v", "ReplaceExplorer", "/t", "REG_DWORD", "/d", "0", "/f",
        ]);
        let _ = Command::new("explorer.exe").spawn();
        Ok("Restored Stock Windows Explorer Shell (sign out / reboot for clean switch).".into())
    }
}

fn set_uwp_runtime_enabled(enable: bool) -> Result<String, String> {
    for exe in UWP_SHELL_EXES {
        let key = format!(r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\{exe}");
        if enable {
            let _ = run_reg(&["delete", &key, "/v", "Debugger", "/f"]);
        } else {
            run_reg(&["add", &key, "/v", "Debugger", "/t", "REG_SZ", "/d", "cmd.exe /c exit", "/f"])?;
            let _ = run_cmd_hidden("taskkill", &["/IM", exe, "/F"]);
        }
    }
    if enable {
        let _ = Command::new(r"C:\Windows\System32\ShellAppRuntime.exe").spawn();
        Ok("UWP & Store Runtime ENABLED (Microsoft Store / UWP apps allowed).".into())
    } else {
        Ok("UWP & Store Hosts BLOCKED (~75+ MB idle RAM saved; Store paused).".into())
    }
}

fn set_defender_enabled(enable: bool) -> Result<String, String> {
    if enable {
        let _ = run_reg(&["delete", r"HKLM\SOFTWARE\Policies\Microsoft\Windows Defender", "/f"]);
        for (svc, start) in [
            ("WinDefend", "2"),
            ("WdNisSvc", "3"),
            ("Sense", "3"),
            ("MDCoreSvc", "2"),
            ("SecurityHealthService", "2"),
        ] {
            let _ = run_reg(&[
                "add", &format!(r"HKLM\SYSTEM\CurrentControlSet\Services\{svc}"),
                "/v", "Start", "/t", "REG_DWORD", "/d", start, "/f",
            ]);
        }
        let _ = run_cmd_hidden("sc", &["start", "WinDefend"]);
        Ok("Windows Defender RESTORED (Reboot recommended to reload protection service).".into())
    } else {
        let tp = reg_query_dword(
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Microsoft\Windows Defender\Features",
            "TamperProtection",
        );
        if tp.is_some_and(|v| v == 5 || v == 1) {
            let _ = shell_open("windowsdefender://threat/");
            return Err("Tamper Protection is ON — disable 'Tamper protection' in Windows Security first.".into());
        }
        let wd_test = run_reg(&[
            "add", r"HKLM\SYSTEM\CurrentControlSet\Services\WinDefend",
            "/v", "Start", "/t", "REG_DWORD", "/d", "4", "/f",
        ]);
        if let Err(e) = wd_test {
            let _ = shell_open("windowsdefender://threat/");
            return Err(format!("Blocked by Tamper Protection/TrustedInstaller ({e}) — turn OFF Tamper Protection in Windows Security."));
        }
        for svc in ["WdNisSvc", "Sense", "MDCoreSvc", "SecurityHealthService"] {
            let _ = run_reg(&[
                "add", &format!(r"HKLM\SYSTEM\CurrentControlSet\Services\{svc}"),
                "/v", "Start", "/t", "REG_DWORD", "/d", "4", "/f",
            ]);
        }
        let _ = run_reg(&[
            "add", r"HKLM\SOFTWARE\Policies\Microsoft\Windows Defender",
            "/v", "DisableAntiSpyware", "/t", "REG_DWORD", "/d", "1", "/f",
        ]);
        let _ = run_reg(&[
            "add", r"HKLM\SOFTWARE\Policies\Microsoft\Windows Defender\Real-Time Protection",
            "/v", "DisableRealtimeMonitoring", "/t", "REG_DWORD", "/d", "1", "/f",
        ]);
        let _ = run_reg(&[
            "add", r"HKLM\SOFTWARE\Policies\Microsoft\Windows Defender\Real-Time Protection",
            "/v", "DisableBehaviorMonitoring", "/t", "REG_DWORD", "/d", "1", "/f",
        ]);
        for svc in ["WinDefend", "WdNisSvc", "Sense"] {
            let _ = run_cmd_hidden("sc", &["stop", svc]);
        }
        Ok("Windows Defender DISABLED (Reboot PC/VM to free ~150-250 MB MsMpEng RAM).".into())
    }
}

fn set_printer_bio_enabled(enable: bool) -> Result<String, String> {
    if enable {
        run_reg(&["add", r"HKLM\SYSTEM\CurrentControlSet\Services\Spooler", "/v", "Start", "/t", "REG_DWORD", "/d", "2", "/f"])?;
        let _ = run_reg(&["add", r"HKLM\SYSTEM\CurrentControlSet\Services\WbioSrvc", "/v", "Start", "/t", "REG_DWORD", "/d", "3", "/f"]);
        let _ = run_cmd_hidden("sc", &["start", "Spooler"]);
        Ok("Print Spooler & Biometric services ENABLED.".into())
    } else {
        let _ = run_cmd_hidden("sc", &["stop", "Spooler"]);
        let _ = run_cmd_hidden("sc", &["stop", "WbioSrvc"]);
        run_reg(&["add", r"HKLM\SYSTEM\CurrentControlSet\Services\Spooler", "/v", "Start", "/t", "REG_DWORD", "/d", "4", "/f"])?;
        let _ = run_reg(&["add", r"HKLM\SYSTEM\CurrentControlSet\Services\WbioSrvc", "/v", "Start", "/t", "REG_DWORD", "/d", "4", "/f"]);
        Ok("Print Spooler & Fingerprint Biometrics DISABLED (RAM saved).".into())
    }
}

fn set_taskmgr_ifeo(enable_rust: bool) -> Result<String, String> {
    let key = r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\taskmgr.exe";
    if enable_rust {
        let tm = resolve_tool_path("Task manager.exe", false)
            .ok_or_else(|| "Task manager.exe / rtaskmgr-win32.exe not found on this PC.".to_string())?;
        run_reg(&[
            "add", key, "/v", "Debugger", "/t", "REG_SZ", "/d", &format!("\"{}\"", tm.display()), "/f",
        ])?;
        Ok("Task Manager routed to Lightweight Rust Task Manager (Ctrl+Shift+Esc).".into())
    } else {
        let _ = run_reg(&["delete", key, "/v", "Debugger", "/f"]);
        Ok("Restored default Windows Task Manager.".into())
    }
}

fn set_search_replacement(enable_rust: bool) -> Result<String, String> {
    let key = r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\SearchHost.exe";
    if enable_rust {
        let rl = resolve_tool_path("rs-launcher.exe", false)
            .ok_or_else(|| "rs-launcher.exe not found on this PC.".to_string())?;
        run_reg(&["add", key, "/v", "Debugger", "/t", "REG_SZ", "/d", "cmd.exe /c exit", "/f"])?;
        let _ = run_cmd_hidden("reg", &[
            "add",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
            "/v", "rs-launcher", "/t", "REG_SZ", "/d", &format!("\"{}\"", rl.display()), "/f",
        ]);
        let _ = Command::new(rl).spawn();
        Ok("Rust Search (Alt+Space) active & SearchHost disabled.".into())
    } else {
        let _ = run_reg(&["delete", key, "/v", "Debugger", "/f"]);
        let _ = run_cmd_hidden("reg", &["delete", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run", "/v", "rs-launcher", "/f"]);
        Ok("Restored default Windows SearchHost.".into())
    }
}

fn set_power_plan(high_perf: bool) -> Result<String, String> {
    let guid = if high_perf {
        "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c"
    } else {
        "381b4222-f694-41f0-9685-ff5bb260df2e"
    };
    run_cmd_hidden("powercfg", &["/setactive", guid])?;
    Ok(if high_perf {
        "Activated High Performance power plan.".into()
    } else {
        "Restored Balanced power plan.".into()
    })
}

fn set_hibernation(enable: bool) -> Result<String, String> {
    run_cmd_hidden("powercfg", &["/hibernate", if enable { "on" } else { "off" }])?;
    Ok(if enable {
        "Hibernation ENABLED (hiberfil.sys restored).".into()
    } else {
        "Hibernation DISABLED (saved hiberfil.sys SSD space).".into()
    })
}

fn open_url_shell(url: &str) -> Result<(), String> {
    let op = wide("open");
    let target = wide(url);
    let res = unsafe { ShellExecuteW(null_mut(), op.as_ptr(), target.as_ptr(), null(), null(), SW_SHOWNORMAL) };
    if (res as isize) <= 32 {
        return Err(format!("ShellExecuteW failed ({})", res as isize));
    }
    Ok(())
}

fn static_ui_from_state(
    drag_full: Option<&str>,
    min_anim: Option<&str>,
    transparency: Option<u32>,
    override_txt: Option<&str>,
) -> bool {
    if let Some(txt) = override_txt {
        let low = txt.trim().to_ascii_lowercase();
        if matches!(low.as_str(), "1" | "true" | "on" | "static") {
            return true;
        }
        if matches!(low.as_str(), "0" | "false" | "off") {
            return false;
        }
    }
    drag_full.is_some_and(|s| s.trim() == "0")
        && min_anim.is_some_and(|s| s.trim() == "0")
        && transparency == Some(0)
}

fn set_static_ui_enabled(enable: bool) -> Result<String, String> {
    #[repr(C)]
    struct AnimInfo {
        cb_size: u32,
        min_animate: i32,
    }
    let val = if enable { "0" } else { "1" };
    let dword = if enable { "0" } else { "1" };
    let vfx = if enable { "2" } else { "0" };
    let mask = if enable { "9012038010000000" } else { "9E1E078012000000" };
    let menu_delay = if enable { "0" } else { "400" };

    let _ = run_cmd_hidden("reg", &["add", r"HKCU\Control Panel\Desktop", "/v", "DragFullWindows", "/t", "REG_SZ", "/d", val, "/f"]);
    let _ = run_cmd_hidden("reg", &["add", r"HKCU\Control Panel\Desktop", "/v", "MenuShowDelay", "/t", "REG_SZ", "/d", menu_delay, "/f"]);
    let _ = run_cmd_hidden("reg", &["add", r"HKCU\Control Panel\Desktop", "/v", "UserPreferencesMask", "/t", "REG_BINARY", "/d", mask, "/f"]);
    let _ = run_cmd_hidden("reg", &["add", r"HKCU\Control Panel\Desktop\WindowMetrics", "/v", "MinAnimate", "/t", "REG_SZ", "/d", val, "/f"]);
    let _ = run_cmd_hidden("reg", &["add", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\VisualEffects", "/v", "VisualFXSetting", "/t", "REG_DWORD", "/d", vfx, "/f"]);
    for sub in [
        "AnimateMinMax", "ComboBoxAnimation", "ControlAnimations", "CursorShadow",
        "DragFullWindows", "DropShadow", "DWMAeroPeekEnabled", "ListBoxSmoothScrolling",
        "MenuAnimation", "SelectionFade", "TaskbarAnimations", "TooltipAnimation",
    ] {
        let key = format!(r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\VisualEffects\{sub}");
        let _ = run_cmd_hidden("reg", &["add", &key, "/v", "DefaultApplied", "/t", "REG_DWORD", "/d", dword, "/f"]);
    }
    let _ = run_cmd_hidden("reg", &["add", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "/v", "EnableTransparency", "/t", "REG_DWORD", "/d", dword, "/f"]);
    let _ = run_cmd_hidden("reg", &["add", r"HKCU\Software\Microsoft\Windows\DWM", "/v", "EnableAeroPeek", "/t", "REG_DWORD", "/d", dword, "/f"]);
    let _ = run_cmd_hidden("reg", &["add", r"HKCU\Software\Microsoft\Windows\DWM", "/v", "AlwaysHibernateThumbnails", "/t", "REG_DWORD", "/d", "0", "/f"]);

    if let Some(pd) = std::env::var_os("ProgramData") {
        let dir = PathBuf::from(pd).join("WinRust");
        let _ = fs::create_dir_all(&dir);
        let _ = fs::write(dir.join("static-ui.txt"), if enable { "1" } else { "0" });
    }

    let anim_flag = if enable { 0usize } else { 1usize };
    let drag_flag = if enable { 0u32 } else { 1u32 };
    let flags = SPIF_UPDATEINIFILE | SPIF_SENDCHANGE;
    let mut anim_info = AnimInfo { cb_size: size_of::<AnimInfo>() as u32, min_animate: if enable { 0 } else { 1 } };
    unsafe {
        // SPI_SETDRAGFULLWINDOWS = 0x0025 (outline drag), SPI_SETANIMATION = 0x0049
        SystemParametersInfoW(0x0025, drag_flag, null_mut(), flags);
        SystemParametersInfoW(0x0049, anim_info.cb_size, (&mut anim_info as *mut AnimInfo).cast(), flags);
        // ClientArea, Menu, ComboBox, ListBox, Tooltip, UIEffects animations
        for spi in [0x1043u32, 0x1003, 0x1005, 0x1007, 0x1017, 0x103F] {
            SystemParametersInfoW(spi, 0, anim_flag as *mut _, flags);
        }
    }
    Ok(if enable {
        "Static UI Mode ACTIVE (DragFullWindows=0, Transparansi & animasi Win11+WinRust OFF).".into()
    } else {
        "Standard Windows 11 animations & effects restored.".into()
    })
}

fn set_wifi_location_enabled(enable: bool) -> Result<String, String> {
    if enable {
        for loc in [
            r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\location",
            r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\location\NonPackaged",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\location",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\location\NonPackaged",
        ] {
            let _ = run_reg(&["add", loc, "/v", "Value", "/t", "REG_SZ", "/d", "Allow", "/f"]);
        }
        let _ = run_reg(&[
            "add",
            r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Sensor\Overrides\{BFA794E4-F964-4FDB-90F6-51056BFE4B44}",
            "/v", "SensorPermissionState", "/t", "REG_DWORD", "/d", "1", "/f",
        ]);
        let _ = run_reg(&[
            "add",
            r"HKLM\SYSTEM\CurrentControlSet\Services\lfsvc\Service\Configuration",
            "/v", "Status", "/t", "REG_DWORD", "/d", "1", "/f",
        ]);
        for svc in ["WlanSvc", "lfsvc", "Wcmsvc", "Dhcp", "Dnscache"] {
            let _ = run_reg(&[
                "add", &format!(r"HKLM\SYSTEM\CurrentControlSet\Services\{svc}"),
                "/v", "Start", "/t", "REG_DWORD", "/d", "2", "/f",
            ]);
            let _ = run_cmd_hidden("sc", &["config", svc, "start=", "auto"]);
            let _ = run_cmd_hidden("sc", &["start", svc]);
        }
        for svc in ["rmsvc", "netprofm", "wcncsvc"] {
            let _ = run_reg(&[
                "add", &format!(r"HKLM\SYSTEM\CurrentControlSet\Services\{svc}"),
                "/v", "Start", "/t", "REG_DWORD", "/d", "3", "/f",
            ]);
            let _ = run_cmd_hidden("sc", &["start", svc]);
        }
        Ok("Wi-Fi, WLAN & Location ENABLED (WlanSvc, lfsvc, rmsvc & desktop app consent Allow).".into())
    } else {
        for loc in [
            r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\location",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\location",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\location\NonPackaged",
        ] {
            let _ = run_reg(&["add", loc, "/v", "Value", "/t", "REG_SZ", "/d", "Deny", "/f"]);
        }
        Ok("Location consent set to Deny (Wi-Fi WlanSvc remains active).".into())
    }
}

// =========================================================================
// Pure Win32 UI Renderer (Double-buffered GDI, PerMonitorV2 DPI)
// =========================================================================

fn make_font(hdc: HDC, pt: i32, bold: bool) -> HFONT {
    let log_pix = unsafe { GetDeviceCaps(hdc, LOGPIXELSY as i32) }.max(96);
    let height = -((pt * log_pix) / 72);
    let weight = if bold { FW_SEMIBOLD as i32 } else { FW_NORMAL as i32 };
    let face = wide("Segoe UI");
    unsafe {
        CreateFontW(
            height, 0, 0, 0, weight, 0, 0, 0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            (DEFAULT_PITCH | FF_DONTCARE) as u32,
            face.as_ptr(),
        )
    }
}

fn fill_rect(hdc: HDC, r: RECT, col: COLORREF) {
    unsafe {
        let br = CreateSolidBrush(col);
        FillRect(hdc, &r, br);
        DeleteObject(br);
    }
}

fn frame_rect(hdc: HDC, r: RECT, col: COLORREF) {
    unsafe {
        let br = CreateSolidBrush(col);
        FrameRect(hdc, &r, br);
        DeleteObject(br);
    }
}

fn draw_text(hdc: HDC, text: &str, r: RECT, col: COLORREF, flags: u32) {
    let mut w = wide(text);
    let mut rc = r;
    unsafe {
        SetTextColor(hdc, col);
        SetBkMode(hdc, TRANSPARENT as i32);
        DrawTextW(hdc, w.as_mut_ptr(), (w.len() - 1) as i32, &mut rc, flags);
    }
}

fn draw_button(
    state: &mut AppState,
    hdc: HDC,
    rect: RECT,
    label: &str,
    action: Action,
    primary: bool,
    disabled: bool,
) {
    let hovered = !disabled && state.hover == Some(action);
    let bg = if disabled {
        C_SURFACE
    } else if primary {
        if hovered { 0x00FF964F } else { C_ACCENT }
    } else if hovered {
        C_HOVER
    } else {
        C_CARD
    };
    let brd = if primary { C_ACCENT } else { C_BORDER };
    let fg = if disabled { C_MUTED } else { C_TEXT };
    fill_rect(hdc, rect, bg);
    frame_rect(hdc, rect, brd);
    draw_text(hdc, label, rect, fg, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    if !disabled {
        state.hit_boxes.push(HitBox { rect, action });
    }
}

fn paint_window(state: &mut AppState, hdc: HDC, client: RECT) {
    state.hit_boxes.clear();
    let w = (client.right - client.left).max(1);
    let h = (client.bottom - client.top).max(1);

    let mem_dc = unsafe { CreateCompatibleDC(hdc) };
    let mem_bmp = unsafe { CreateCompatibleBitmap(hdc, w, h) };
    let old_bmp = unsafe { SelectObject(mem_dc, mem_bmp) };

    let f_title = make_font(mem_dc, 12, true);
    let f_head = make_font(mem_dc, 11, true);
    let f_body = make_font(mem_dc, 9, false);
    let f_bold = make_font(mem_dc, 9, true);
    let f_small = make_font(mem_dc, 8, false);
    let old_font = unsafe { SelectObject(mem_dc, f_body) };

    fill_rect(mem_dc, client, C_BG);

    // Sidebar
    let sb_w = state.s(200);
    let sb_rc = RECT { left: 0, top: 0, right: sb_w, bottom: h };
    fill_rect(mem_dc, sb_rc, C_SURFACE);
    fill_rect(mem_dc, RECT { left: sb_w - 1, top: 0, right: sb_w, bottom: h }, C_BORDER);

    unsafe { SelectObject(mem_dc, f_title) };
    draw_text(
        mem_dc,
        "Yuukaa Toolbox",
        RECT { left: state.s(18), top: state.s(18), right: sb_w - state.s(10), bottom: state.s(46) },
        C_TEXT,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
    );
    unsafe { SelectObject(mem_dc, f_small) };
    draw_text(
        mem_dc,
        "WinRust Yuukaa Control Center",
        RECT { left: state.s(18), top: state.s(42), right: sb_w - state.s(10), bottom: state.s(60) },
        C_MUTED,
        DT_LEFT | DT_SINGLELINE,
    );

    let nav_items = [
        ("System Switches", Tab::Switches, Action::TabSwitches),
        ("Drivers & Hardware", Tab::Drivers, Action::TabDrivers),
        ("App Launcher", Tab::Apps, Action::TabApps),
        ("Quick Install", Tab::QuickInstall, Action::TabInstall),
        ("About Toolbox", Tab::About, Action::TabAbout),
    ];
    for (i, &(label, tab, act)) in nav_items.iter().enumerate() {
        let top = state.s(78) + (i as i32) * state.s(40);
        let rc = RECT { left: state.s(10), top, right: sb_w - state.s(10), bottom: top + state.s(34) };
        let active = state.tab == tab;
        let bg = if active { C_SEL } else if state.hover == Some(act) { C_HOVER } else { C_SURFACE };
        fill_rect(mem_dc, rc, bg);
        if active {
            fill_rect(mem_dc, RECT { left: rc.left, top: rc.top + 4, right: rc.left + 3, bottom: rc.bottom - 4 }, C_ACCENT);
        }
        unsafe { SelectObject(mem_dc, if active { f_bold } else { f_body }) };
        draw_text(
            mem_dc,
            label,
            RECT { left: rc.left + state.s(14), top: rc.top, right: rc.right - state.s(8), bottom: rc.bottom },
            if active { C_TEXT } else { C_MUTED },
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        state.hit_boxes.push(HitBox { rect: rc, action: act });
    }

    unsafe { SelectObject(mem_dc, f_small) };
    draw_text(
        mem_dc,
        "Created by Azis Maulana\n(Yuukaa Developer)",
        RECT { left: state.s(14), top: h - state.s(48), right: sb_w - state.s(10), bottom: h - state.s(10) },
        C_MUTED,
        DT_LEFT,
    );

    // Top bar
    let top_h = state.s(50);
    let main_x = sb_w + state.s(18);
    let main_r = w - state.s(18);
    fill_rect(mem_dc, RECT { left: sb_w, top: 0, right: w, bottom: top_h }, C_BG);
    fill_rect(mem_dc, RECT { left: sb_w, top: top_h - 1, right: w, bottom: top_h }, C_BORDER);

    let (adm_txt, adm_col) = if state.sys.is_admin {
        ("Privilege: ADMINISTRATOR", C_GREEN)
    } else {
        ("Privilege: STANDARD USER", C_AMBER)
    };
    unsafe { SelectObject(mem_dc, f_bold) };
    draw_text(
        mem_dc,
        adm_txt,
        RECT { left: main_x, top: state.s(10), right: main_x + state.s(220), bottom: state.s(38) },
        adm_col,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
    );

    let def_txt = if state.sys.defender_active {
        format!("Defender: ON  |  YuukaaGuard: {}", state.sys.guard_sigs)
    } else {
        format!("Defender: PAUSED  |  YuukaaGuard: {}", state.sys.guard_sigs)
    };
    unsafe { SelectObject(mem_dc, f_body) };
    draw_text(
        mem_dc,
        &def_txt,
        RECT { left: main_x + state.s(225), top: state.s(10), right: main_r - state.s(220), bottom: state.s(38) },
        C_MUTED,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
    );

    unsafe { SelectObject(mem_dc, f_bold) };
    if !state.sys.is_admin {
        draw_button(
            state,
            mem_dc,
            RECT { left: main_r - state.s(215), top: state.s(10), right: main_r - state.s(86), bottom: state.s(38) },
            "Run as Admin",
            Action::RestartAdmin,
            true,
            false,
        );
    }
    draw_button(
        state,
        mem_dc,
        RECT { left: main_r - state.s(80), top: state.s(10), right: main_r, bottom: state.s(38) },
        "Refresh",
        Action::RefreshStatus,
        false,
        state.busy,
    );

    // Footer status bar
    let foot_h = state.s(28);
    fill_rect(mem_dc, RECT { left: sb_w, top: h - foot_h, right: w, bottom: h }, C_SURFACE);
    fill_rect(mem_dc, RECT { left: sb_w, top: h - foot_h, right: w, bottom: h - foot_h + 1 }, C_BORDER);
    unsafe { SelectObject(mem_dc, f_small) };
    let status_col = if state.status_line.starts_with("Error:") || state.status_line.starts_with("Failed") {
        C_RED
    } else {
        C_AMBER
    };
    draw_text(
        mem_dc,
        &state.status_line.clone(),
        RECT { left: main_x, top: h - foot_h + state.s(4), right: main_r, bottom: h - state.s(4) },
        status_col,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
    );

    // Content area
    let content = RECT { left: main_x, top: top_h + state.s(14), right: main_r, bottom: h - foot_h - state.s(12) };
    match state.tab {
        Tab::Switches => paint_switches_tab(state, mem_dc, content, f_head, f_bold, f_body, f_small),
        Tab::Drivers => paint_drivers_tab(state, mem_dc, content, f_head, f_bold, f_body, f_small),
        Tab::Apps => paint_apps_tab(state, mem_dc, content, f_head, f_bold, f_small),
        Tab::QuickInstall => paint_install_tab(state, mem_dc, content, f_head, f_bold, f_small),
        Tab::About => paint_about_tab(state, mem_dc, content, f_head, f_bold, f_body),
    }

    unsafe {
        BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
        SelectObject(mem_dc, old_font);
        DeleteObject(f_title);
        DeleteObject(f_head);
        DeleteObject(f_body);
        DeleteObject(f_bold);
        DeleteObject(f_small);
        SelectObject(mem_dc, old_bmp);
        DeleteObject(mem_bmp);
        DeleteDC(mem_dc);
    }
}

fn paint_switches_tab(
    state: &mut AppState,
    hdc: HDC,
    area: RECT,
    f_head: HFONT,
    f_bold: HFONT,
    f_body: HFONT,
    f_small: HFONT,
) {
    unsafe { SelectObject(hdc, f_head) };
    draw_text(
        hdc,
        "System Switches (Safe Live Toggles — Reversible Anytime)",
        RECT { left: area.left, top: area.top, right: area.right, bottom: area.top + state.s(26) },
        C_TEXT,
        DT_LEFT | DT_SINGLELINE,
    );

    let rows: [(&str, &str, &str, bool, Action); 11] = [
        (
            "Windows Update (Permanent Lock)",
            if state.sys.wu_disabled { "LOCKED OFF (Services, DeliveryOpt, policies & tasks off)" } else { "ENABLED (Standard Windows Update active)" },
            if state.sys.wu_disabled { "Enable Update" } else { "Lock Off" },
            state.sys.wu_disabled,
            Action::ToggleWindowsUpdate,
        ),
        (
            "Wi-Fi, WLAN & Location Permission",
            if state.sys.wifi_location_on { "ON (WlanSvc, lfsvc & Desktop Location Allow — Wi-Fi visible)" } else { "LOCATION OFF (Windows 11 24H2+ hides Wi-Fi SSIDs)" },
            if state.sys.wifi_location_on { "Deny Location" } else { "Enable Wi-Fi+Loc" },
            state.sys.wifi_location_on,
            Action::ToggleWifiLocation,
        ),
        (
            "Static UI Mode (Win 7/10 Drag — Zero Anim)",
            if state.sys.static_ui_on { "STATIC ON (DragFullWindows=0, Transparansi & animasi OFF — CPU ringan)" } else { "ANIMATED (Efek transparan & animasi standar Windows 11)" },
            if state.sys.static_ui_on { "Enable Animations" } else { "Static UI Mode" },
            state.sys.static_ui_on,
            Action::ToggleStaticUi,
        ),
        (
            "Permanent Rust Shell & Explorer",
            if state.sys.rust_shell_active { "Winlogon\\Shell = rs-shell + IFEO Explorer -> rust-explorer" } else { "Stock Windows 11 Explorer shell active" },
            if state.sys.rust_shell_active { "Restore Explorer" } else { "Use Rust Shell" },
            state.sys.rust_shell_active,
            Action::ToggleShellMode,
        ),
        (
            "UWP / Store Hosts (Low-RAM Mode)",
            if state.sys.uwp_blocked { "BLOCKED (Saves ~75+ MB idle RAM — Store paused)" } else { "ALLOWED (ShellAppRuntime / UWP hosts active)" },
            if state.sys.uwp_blocked { "Allow Store UWP" } else { "Block for RAM" },
            state.sys.uwp_blocked,
            Action::ToggleUwpRuntime,
        ),
        (
            "Windows Defender (Gaming / Max RAM)",
            if state.sys.defender_active {
                if state.sys.tamper_protection_on {
                    "ON (Tamper Protection active — turn off in Security UI to disable)"
                } else {
                    "ON (Click to disable after confirmation — saves ~150-250 MB)"
                }
            } else {
                "DISABLED (~150-250 MB RAM saved — use YuukaaGuard)"
            },
            if state.sys.defender_active { "Disable Defender" } else { "Enable Defender" },
            !state.sys.defender_active,
            Action::ToggleDefender,
        ),
        (
            "Task Manager (Ctrl+Shift+Esc)",
            if state.sys.taskmgr_ifeo { "Routed via IFEO to Rust Task Manager" } else { "Default Windows Task Manager" },
            if state.sys.taskmgr_ifeo { "Restore Windows" } else { "Use Rust TaskMgr" },
            state.sys.taskmgr_ifeo,
            Action::ToggleTaskMgrIfeo,
        ),
        (
            "Search Engine Replacement",
            if state.sys.search_rust { "SearchHost muted — Alt+Space rs-launcher active" } else { "Default Windows SearchHost" },
            if state.sys.search_rust { "Restore Win Search" } else { "Use Rust Search" },
            state.sys.search_rust,
            Action::ToggleSearchMode,
        ),
        (
            "Printer & Fingerprint Biometrics",
            if state.sys.printer_bio_off { "Spooler & WbioSrvc OFF (Extra idle RAM saved)" } else { "Print Spooler & Biometric sign-in ON" },
            if state.sys.printer_bio_off { "Enable Services" } else { "Disable Both" },
            state.sys.printer_bio_off,
            Action::TogglePrinterBio,
        ),
        (
            "Windows Power Plan",
            if state.sys.high_perf_power { "High Performance active (low CPU parking)" } else { "Balanced plan active" },
            if state.sys.high_perf_power { "Set Balanced" } else { "High Performance" },
            state.sys.high_perf_power,
            Action::TogglePowerPlan,
        ),
        (
            "Hibernation (hiberfil.sys)",
            if state.sys.hibernation_off { "OFF — SSD space reclaimed" } else { "ON — hiberfil.sys present on C:\\" },
            if state.sys.hibernation_off { "Enable Hibernate" } else { "Disable Hibernate" },
            state.sys.hibernation_off,
            Action::ToggleHibernation,
        ),
    ];

    let row_h = state.s(40);
    let gap = state.s(4);
    let y0 = area.top + state.s(30);
    let busy = state.busy;

    for (i, &(title, desc, btn_lbl, ok_flag, act)) in rows.iter().enumerate() {
        let top = y0 + (i as i32) * (row_h + gap);
        if top + row_h > area.bottom {
            break;
        }
        let card = RECT { left: area.left, top, right: area.right, bottom: top + row_h };
        fill_rect(hdc, card, C_CARD);
        frame_rect(hdc, card, C_BORDER);

        let badge_col = if ok_flag { C_GREEN } else { C_AMBER };
        fill_rect(hdc, RECT { left: card.left, top: card.top, right: card.left + 4, bottom: card.bottom }, badge_col);

        let btn_w = state.s(154);
        let btn_rc = RECT {
            left: card.right - btn_w - state.s(12),
            top: card.top + state.s(9),
            right: card.right - state.s(12),
            bottom: card.bottom - state.s(9),
        };

        unsafe { SelectObject(hdc, f_bold) };
        draw_text(
            hdc,
            title,
            RECT { left: card.left + state.s(14), top: card.top + state.s(5), right: btn_rc.left - state.s(10), bottom: card.top + state.s(24) },
            C_TEXT,
            DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
        );
        unsafe { SelectObject(hdc, f_small) };
        draw_text(
            hdc,
            desc,
            RECT { left: card.left + state.s(14), top: card.top + state.s(25), right: btn_rc.left - state.s(10), bottom: card.bottom - state.s(5) },
            if ok_flag { C_GREEN } else { C_MUTED },
            DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
        );

        unsafe { SelectObject(hdc, f_body) };
        draw_button(state, hdc, btn_rc, btn_lbl, act, act == Action::ToggleWindowsUpdate && !ok_flag, busy);
    }
}

fn paint_drivers_tab(
    state: &mut AppState,
    hdc: HDC,
    area: RECT,
    f_head: HFONT,
    f_bold: HFONT,
    f_body: HFONT,
    f_small: HFONT,
) {
    unsafe { SelectObject(hdc, f_head) };
    draw_text(
        hdc,
        "Hardware & Driver Finder (GPU Auto-Detect, WHQL & Offline Backup)",
        RECT { left: area.left, top: area.top, right: area.right, bottom: area.top + state.s(26) },
        C_TEXT,
        DT_LEFT | DT_SINGLELINE,
    );

    let snap = state.drivers.clone();
    let busy = state.busy;

    // System summary card
    let sys_card = RECT { left: area.left, top: area.top + state.s(30), right: area.right, bottom: area.top + state.s(86) };
    fill_rect(hdc, sys_card, C_CARD);
    frame_rect(hdc, sys_card, if snap.has_basic_display_warn { C_RED } else { C_BORDER });
    let model_lbl = if snap.system_model.is_empty() { "Scanning system model & CPU..." } else { &snap.system_model };
    unsafe { SelectObject(hdc, f_bold) };
    draw_text(
        hdc,
        &format!("Device: {model_lbl}"),
        RECT { left: sys_card.left + state.s(12), top: sys_card.top + state.s(6), right: sys_card.right - state.s(12), bottom: sys_card.top + state.s(26) },
        C_TEXT,
        DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
    );
    unsafe { SelectObject(hdc, f_small) };
    let cpu_line = if snap.cpu_summary.is_empty() {
        format!("Driver Backup: {} .inf package(s) in C:\\YuukaaDriversBackup", snap.backup_inf_count)
    } else {
        format!("CPU: {}  |  Offline Backup: {} .inf in C:\\YuukaaDriversBackup", snap.cpu_summary, snap.backup_inf_count)
    };
    draw_text(
        hdc,
        &cpu_line,
        RECT { left: sys_card.left + state.s(12), top: sys_card.top + state.s(28), right: sys_card.right - state.s(12), bottom: sys_card.top + state.s(50) },
        if snap.has_basic_display_warn { C_AMBER } else { C_MUTED },
        DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
    );

    // 6-button driver action grid (2 rows x 3 cols)
    let btn_gap = state.s(8);
    let btn_w = ((area.right - area.left) - 2 * btn_gap) / 3;
    let btn_h = state.s(30);
    let row1_y = sys_card.bottom + state.s(8);
    let row2_y = row1_y + btn_h + state.s(6);
    let need_drv = snap.has_basic_display_warn || !snap.problems.is_empty();
    let actions = [
        ("Scan Hardware & GPU", Action::DrvScanHardware, false),
        ("Check Online Catalog", Action::DrvCheckOnline, false),
        ("Auto-Install Drivers (Temp WU)", Action::DrvTempWuInstall, need_drv),
        ("Open Official Vendor Page", Action::DrvOpenVendorPage, false),
        ("Backup Drivers (.INF)", Action::DrvBackupOffline, false),
        ("Restore Offline Drivers", Action::DrvRestoreOffline, false),
    ];
    unsafe { SelectObject(hdc, f_body) };
    for (i, &(lbl, act, prim)) in actions.iter().enumerate() {
        let r = (i as i32) / 3;
        let c = (i as i32) % 3;
        let left = area.left + c * (btn_w + btn_gap);
        let top = if r == 0 { row1_y } else { row2_y };
        let rc = RECT { left, top, right: left + btn_w, bottom: top + btn_h };
        draw_button(state, hdc, rc, lbl, act, prim, busy && act != Action::DrvOpenVendorPage);
    }

    // Detected GPUs section
    let mut y = row2_y + btn_h + state.s(12);
    unsafe { SelectObject(hdc, f_bold) };
    draw_text(
        hdc,
        "Detected Display / GPU Adapters",
        RECT { left: area.left, top: y, right: area.right, bottom: y + state.s(20) },
        C_TEXT,
        DT_LEFT | DT_SINGLELINE,
    );
    y += state.s(22);

    if snap.gpus.is_empty() {
        let empty_rc = RECT { left: area.left, top: y, right: area.right, bottom: y + state.s(36) };
        fill_rect(hdc, empty_rc, C_CARD);
        frame_rect(hdc, empty_rc, C_BORDER);
        unsafe { SelectObject(hdc, f_small) };
        draw_text(hdc, "Click 'Scan Hardware & GPU' to detect NVIDIA / AMD / Intel adapters.", empty_rc, C_MUTED, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        y += state.s(42);
    } else {
        for gpu in snap.gpus.iter().take(2) {
            let card_h = state.s(54);
            let card = RECT { left: area.left, top: y, right: area.right, bottom: y + card_h };
            fill_rect(hdc, card, C_CARD);
            frame_rect(hdc, card, if gpu.is_basic_display { C_RED } else { C_BORDER });
            let bar_col = if gpu.is_basic_display { C_RED } else { C_GREEN };
            fill_rect(hdc, RECT { left: card.left, top: card.top, right: card.left + 4, bottom: card.bottom }, bar_col);
            unsafe { SelectObject(hdc, f_bold) };
            let head_txt = if gpu.is_basic_display {
                format!("[WARNING: NO GPU DRIVER] {}", gpu.name)
            } else {
                format!("[{}] {}  |  v{} ({})", gpu.vendor, gpu.name, gpu.driver_ver, gpu.driver_date)
            };
            draw_text(
                hdc,
                &head_txt,
                RECT { left: card.left + state.s(12), top: card.top + state.s(5), right: card.right - state.s(10), bottom: card.top + state.s(25) },
                if gpu.is_basic_display { C_RED } else { C_TEXT },
                DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            unsafe { SelectObject(hdc, f_small) };
            let sub_txt = if gpu.online_hint.is_empty() {
                format!("Hardware ID: {}", gpu.hw_key)
            } else {
                format!("{}  |  Online: {}", gpu.hw_key, gpu.online_hint)
            };
            draw_text(
                hdc,
                &sub_txt,
                RECT { left: card.left + state.s(12), top: card.top + state.s(28), right: card.right - state.s(10), bottom: card.bottom - state.s(5) },
                if gpu.online_hint.is_empty() { C_MUTED } else { C_GREEN },
                DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            y += card_h + state.s(6);
        }
    }

    // Missing / error PnP devices section
    y += state.s(4);
    unsafe { SelectObject(hdc, f_bold) };
    draw_text(
        hdc,
        &format!("Missing / Problem PnP Devices ({})", snap.problems.len()),
        RECT { left: area.left, top: y, right: area.right, bottom: y + state.s(20) },
        C_TEXT,
        DT_LEFT | DT_SINGLELINE,
    );
    y += state.s(22);

    if snap.problems.is_empty() {
        let ok_rc = RECT { left: area.left, top: y, right: area.right, bottom: (y + state.s(38)).min(area.bottom) };
        fill_rect(hdc, ok_rc, C_CARD);
        frame_rect(hdc, ok_rc, C_BORDER);
        unsafe { SelectObject(hdc, f_small) };
        draw_text(
            hdc,
            "All PnP hardware devices have working drivers installed (0 ConfigManager error codes).",
            RECT { left: ok_rc.left + state.s(12), top: ok_rc.top, right: ok_rc.right - state.s(12), bottom: ok_rc.bottom },
            C_GREEN,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
        );
    } else {
        let row_h = state.s(38);
        for p in snap.problems.iter() {
            if y + row_h > area.bottom {
                break;
            }
            let rc = RECT { left: area.left, top: y, right: area.right, bottom: y + row_h };
            fill_rect(hdc, rc, C_CARD);
            frame_rect(hdc, rc, C_AMBER);
            unsafe { SelectObject(hdc, f_bold) };
            draw_text(
                hdc,
                &format!("{} ({}) — Err {}", p.name, p.class_name, p.err_code),
                RECT { left: rc.left + state.s(10), top: rc.top + state.s(3), right: rc.right - state.s(10), bottom: rc.top + state.s(19) },
                C_AMBER,
                DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            unsafe { SelectObject(hdc, f_small) };
            let sub = if p.online_hint.is_empty() { p.hw_key.clone() } else { format!("{} -> {}", p.hw_key, p.online_hint) };
            draw_text(
                hdc,
                &sub,
                RECT { left: rc.left + state.s(10), top: rc.top + state.s(20), right: rc.right - state.s(10), bottom: rc.bottom - state.s(2) },
                C_MUTED,
                DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            y += row_h + state.s(4);
        }
    }
}

fn paint_apps_tab(state: &mut AppState, hdc: HDC, area: RECT, f_head: HFONT, f_bold: HFONT, f_small: HFONT) {
    unsafe { SelectObject(hdc, f_head) };
    draw_text(
        hdc,
        "Installed Rust & YuukaaSuite Applications",
        RECT { left: area.left, top: area.top, right: area.right, bottom: area.top + state.s(26) },
        C_TEXT,
        DT_LEFT | DT_SINGLELINE,
    );

    let cols = 2;
    let gap = state.s(8);
    let col_w = ((area.right - area.left) - gap) / cols;
    let card_h = state.s(64);
    let y0 = area.top + state.s(32);

    for (idx, app) in APPS.iter().enumerate() {
        let r = (idx as i32) / cols;
        let c = (idx as i32) % cols;
        let left = area.left + c * (col_w + gap);
        let top = y0 + r * (card_h + gap);
        if top + card_h > area.bottom {
            break;
        }
        let card = RECT { left, top, right: left + col_w, bottom: top + card_h };
        let present = resolve_tool_path(app.exe, app.suite_folder).is_some();
        let act = Action::LaunchApp(idx);
        let hovered = state.hover == Some(act);

        fill_rect(hdc, card, if hovered { C_HOVER } else { C_CARD });
        frame_rect(hdc, card, if hovered { C_ACCENT } else { C_BORDER });

        let btn_rc = RECT { left: card.right - state.s(82), top: card.top + state.s(20), right: card.right - state.s(10), bottom: card.bottom - state.s(20) };
        unsafe { SelectObject(hdc, f_bold) };
        draw_text(
            hdc,
            app.name,
            RECT { left: card.left + state.s(12), top: card.top + state.s(10), right: btn_rc.left - state.s(8), bottom: card.top + state.s(30) },
            C_TEXT,
            DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
        );
        unsafe { SelectObject(hdc, f_small) };
        draw_text(
            hdc,
            app.desc,
            RECT { left: card.left + state.s(12), top: card.top + state.s(32), right: btn_rc.left - state.s(8), bottom: card.bottom - state.s(6) },
            C_MUTED,
            DT_LEFT | DT_WORDBREAK,
        );
        draw_button(
            state,
            hdc,
            btn_rc,
            if present { "Launch" } else { "Missing" },
            act,
            present,
            !present,
        );
    }
}

fn paint_install_tab(state: &mut AppState, hdc: HDC, area: RECT, f_head: HFONT, f_bold: HFONT, f_small: HFONT) {
    unsafe { SelectObject(hdc, f_head) };
    draw_text(
        hdc,
        "Quick Install Essential Runtimes & Apps (via Official winget)",
        RECT { left: area.left, top: area.top, right: area.right, bottom: area.top + state.s(26) },
        C_TEXT,
        DT_LEFT | DT_SINGLELINE,
    );

    let row_h = state.s(60);
    let gap = state.s(9);
    let y0 = area.top + state.s(34);
    for (idx, pkg) in PACKAGES.iter().enumerate() {
        let top = y0 + (idx as i32) * (row_h + gap);
        if top + row_h > area.bottom {
            break;
        }
        let card = RECT { left: area.left, top, right: area.right, bottom: top + row_h };
        fill_rect(hdc, card, C_CARD);
        frame_rect(hdc, card, C_BORDER);

        let btn_rc = RECT {
            left: card.right - state.s(140),
            top: card.top + state.s(12),
            right: card.right - state.s(12),
            bottom: card.bottom - state.s(12),
        };
        unsafe { SelectObject(hdc, f_bold) };
        draw_text(
            hdc,
            pkg.title,
            RECT { left: card.left + state.s(14), top: card.top + state.s(8), right: btn_rc.left - state.s(10), bottom: card.top + state.s(28) },
            C_TEXT,
            DT_LEFT | DT_SINGLELINE,
        );
        unsafe { SelectObject(hdc, f_small) };
        draw_text(
            hdc,
            &format!("{}  [{}]", pkg.desc, pkg.winget_id),
            RECT { left: card.left + state.s(14), top: card.top + state.s(31), right: btn_rc.left - state.s(10), bottom: card.bottom - state.s(6) },
            C_MUTED,
            DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
        );
        draw_button(state, hdc, btn_rc, "Install", Action::WingetInstall(idx), true, false);
    }
}

fn paint_about_tab(state: &mut AppState, hdc: HDC, area: RECT, f_head: HFONT, f_bold: HFONT, f_body: HFONT) {
    let card = RECT { left: area.left, top: area.top, right: area.right, bottom: area.top + state.s(370) };
    fill_rect(hdc, card, C_CARD);
    frame_rect(hdc, card, C_BORDER);

    unsafe { SelectObject(hdc, f_head) };
    draw_text(
        hdc,
        "Yuukaa Toolbox v0.1.2 — Standalone Windows Control Center",
        RECT { left: card.left + state.s(18), top: card.top + state.s(18), right: card.right - state.s(18), bottom: card.top + state.s(46) },
        C_TEXT,
        DT_LEFT | DT_SINGLELINE,
    );

    unsafe { SelectObject(hdc, f_bold) };
    draw_text(
        hdc,
        "Created by Azis Maulana (Yuukaa Developer) — MIT OR Apache-2.0",
        RECT { left: card.left + state.s(18), top: card.top + state.s(48), right: card.right - state.s(18), bottom: card.top + state.s(70) },
        C_ACCENT,
        DT_LEFT | DT_SINGLELINE,
    );

    unsafe { SelectObject(hdc, f_body) };
    let arch = if cfg!(target_pointer_width = "64") { "x64 (64-bit)" } else { "x86 (32-bit)" };
    let info = format!(
        "Build Architecture : {} (+crt-static, zero VCRUNTIME140 dependency)\n\
         Compatibility      : Windows 10 / 11 (x86 & x64) — standalone or inside Win11-Yuukaa ISO\n\n\
         Features:\n\
         - Windows Update Pause/Enable (stops wuauserv & UsoSvc, blocks policies & UpdateOrchestrator tasks)\n\
         - One-click Power Plan (High Performance / Balanced) & Hibernation SSD reclaim\n\
         - Safe WinRust Shell, Task Manager IFEO, and SearchHost switches (when WinRust tools are installed)\n\
         - Quick Install for VC++ runtimes, 7-Zip, Chrome, Discord, and Steam via official winget\n\n\
         YuukaaGuard DB     : {}\n\
         Active Power Plan  : {}",
        arch,
        state.sys.guard_sigs,
        if state.sys.active_power_guid.is_empty() { "Default" } else { &state.sys.active_power_guid }
    );
    draw_text(
        hdc,
        &info,
        RECT { left: card.left + state.s(18), top: card.top + state.s(82), right: card.right - state.s(18), bottom: card.bottom - state.s(16) },
        C_MUTED,
        DT_LEFT | DT_WORDBREAK,
    );
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut AppState;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    }
    let state = unsafe { &mut *ptr };
    match msg {
        WM_ERASEBKGND => 1,
        WM_DPICHANGED => {
            let new_dpi = (wp & 0xFFFF) as u32;
            if new_dpi > 0 {
                state.dpi = new_dpi;
            }
            unsafe { InvalidateRect(hwnd, null(), 0) };
            0
        }
        WM_WORKER_DONE => {
            state.poll_worker();
            unsafe { InvalidateRect(hwnd, null(), 0) };
            0
        }
        WM_MOUSEMOVE => {
            let x = (lp & 0xFFFF) as i16 as i32;
            let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
            let hit = state
                .hit_boxes
                .iter()
                .rev()
                .find(|h| x >= h.rect.left && x < h.rect.right && y >= h.rect.top && y < h.rect.bottom)
                .map(|h| h.action);
            if hit != state.hover {
                state.hover = hit;
                unsafe { InvalidateRect(hwnd, null(), 0) };
            }
            let mut tme = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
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
        WM_LBUTTONUP => {
            let x = (lp & 0xFFFF) as i16 as i32;
            let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
            if let Some(act) = state
                .hit_boxes
                .iter()
                .rev()
                .find(|h| x >= h.rect.left && x < h.rect.right && y >= h.rect.top && y < h.rect.bottom)
                .map(|h| h.action)
            {
                state.trigger(act);
            }
            0
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            let mut client: RECT = unsafe { std::mem::zeroed() };
            unsafe { GetClientRect(hwnd, &mut client) };
            paint_window(state, hdc, client);
            unsafe { EndPaint(hwnd, &ps) };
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
    unsafe {
        let _ = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let hinst: HINSTANCE = unsafe { GetModuleHandleW(null()) };
    let cls = wide("YuukaaToolboxWnd");
    let icon = unsafe { LoadIconW(hinst, 1 as _) };
    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinst,
        hIcon: icon,
        hCursor: unsafe { LoadCursorW(null_mut(), IDC_ARROW) },
        lpszClassName: cls.as_ptr(),
        ..unsafe { std::mem::zeroed() }
    };
    unsafe { RegisterClassW(&wc) };

    let title = wide("Yuukaa Toolbox — Created by Azis Maulana (Yuukaa Developer)");
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            cls.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            980,
            695,
            null_mut(),
            null_mut(),
            hinst,
            null(),
        )
    };
    if hwnd.is_null() {
        unsafe { CoUninitialize() };
        return;
    }

    let dark: i32 = 1;
    unsafe { DwmSetWindowAttribute(hwnd, 20, (&dark as *const i32).cast(), 4) };

    let mut state = Box::new(AppState::new(hwnd));
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi > 0 {
        state.dpi = dpi;
    }
    unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as _) };

    let mut msg: MSG = unsafe { std::mem::zeroed() };
    while unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    unsafe { CoUninitialize() };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_power_plan_guid_from_powercfg() {
        let sample = "Power Scheme GUID: 8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c  (High performance)";
        assert_eq!(
            parse_power_plan_guid(sample).as_deref(),
            Some("8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c")
        );
        assert_eq!(parse_power_plan_guid("no guid here"), None);
    }

    #[test]
    fn detects_windows_update_disabled_states() {
        assert!(wu_disabled_from_state(Some(4), Some(2), None));
        assert!(wu_disabled_from_state(Some(3), Some(4), Some(1)));
        assert!(!wu_disabled_from_state(Some(3), Some(2), None));
    }

    #[test]
    fn appends_wow64_reg64_only_when_needed() {
        let args = ["add", r"HKLM\SOFTWARE\Test", "/f"];
        assert_eq!(reg_args_with_arch(&args, false), vec!["add", r"HKLM\SOFTWARE\Test", "/f"]);
        assert_eq!(
            reg_args_with_arch(&args, true),
            vec!["add", r"HKLM\SOFTWARE\Test", "/f", "/reg:64"]
        );
    }

    #[test]
    fn detects_64bit_os_from_env_when_wow64() {
        assert!(is_64bit_os_with_env(true));
        if cfg!(target_pointer_width = "64") {
            assert!(is_64bit_os_with_env(false));
        }
    }

    #[test]
    fn detects_static_ui_state_from_override_and_registry() {
        assert!(static_ui_from_state(Some("1"), Some("1"), Some(1), Some("1")));
        assert!(!static_ui_from_state(Some("0"), Some("0"), Some(0), Some("0")));
        assert!(static_ui_from_state(Some("0"), Some("0"), Some(0), None));
        assert!(!static_ui_from_state(Some("1"), Some("0"), Some(0), None));
    }
}
