//! Hardware, GPU, missing PnP driver scanner, online Microsoft Update Catalog lookup,
//! temporary driver-only Windows Update pull, and offline INF backup/restore.

use std::fs;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const BACKUP_DIR: &str = r"C:\YuukaaDriversBackup";

#[derive(Clone, Default)]
pub struct GpuEntry {
    pub name: String,
    pub driver_ver: String,
    pub driver_date: String,
    pub hw_key: String,
    pub vendor: &'static str,
    pub is_basic_display: bool,
    pub online_hint: String,
}

#[derive(Clone)]
pub struct ProblemDev {
    pub name: String,
    pub class_name: String,
    pub err_code: u32,
    pub hw_key: String,
    pub online_hint: String,
}

#[derive(Clone, Default)]
pub struct DriverSnapshot {
    pub system_model: String,
    pub cpu_summary: String,
    pub gpus: Vec<GpuEntry>,
    pub problems: Vec<ProblemDev>,
    pub has_basic_display_warn: bool,
    pub backup_inf_count: usize,
}

/// Extracts short `PCI\VEN_XXXX&DEV_YYYY` or `USB\VID_XXXX&PID_YYYY` key for clean lookups.
pub fn extract_hw_key(pnp_id: &str) -> String {
    let trimmed = pnp_id.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let up = trimmed.to_ascii_uppercase();
    if up.starts_with("PCI\\VEN_") || up.starts_with("USB\\VID_") {
        let mut parts = trimmed.split('&');
        if let (Some(p0), Some(p1)) = (parts.next(), parts.next()) {
            return format!("{p0}&{p1}");
        }
    }
    trimmed.to_string()
}

/// Classifies display adapter vendor and detects CPU software rendering (`Microsoft Basic Display Adapter`).
pub fn classify_gpu_vendor(name: &str, pnp_id: &str) -> (&'static str, bool) {
    let n_low = name.to_ascii_lowercase();
    let p_up = pnp_id.to_ascii_uppercase();
    if n_low.contains("basic display") || n_low.contains("basic render") {
        return ("Basic", true);
    }
    if p_up.contains("VEN_10DE") || n_low.contains("nvidia") || n_low.contains("geforce") || n_low.contains("rtx") || n_low.contains("gtx") {
        return ("NVIDIA", false);
    }
    if p_up.contains("VEN_1002") || n_low.contains("amd") || n_low.contains("radeon") {
        return ("AMD", false);
    }
    if p_up.contains("VEN_8086") || n_low.contains("intel") {
        return ("Intel", false);
    }
    ("Other", false)
}

/// Parses pipe-delimited PowerShell CIM output into structured hardware/GPU/PnP state.
pub fn parse_cim_snapshot(raw: &str, backup_inf_count: usize) -> DriverSnapshot {
    let mut snap = DriverSnapshot {
        backup_inf_count,
        ..Default::default()
    };
    for line in raw.lines() {
        let cols: Vec<&str> = line.split('|').map(str::trim).collect();
        match cols.first().copied() {
            Some("SYS") if cols.len() >= 3 => {
                snap.system_model = cols[1].to_string();
                snap.cpu_summary = cols[2].to_string();
            }
            Some("GPU") if cols.len() >= 5 => {
                let name = cols[1].to_string();
                let pnp_id = cols[4].to_string();
                let (vendor, is_basic) = classify_gpu_vendor(&name, &pnp_id);
                if is_basic {
                    snap.has_basic_display_warn = true;
                }
                snap.gpus.push(GpuEntry {
                    name,
                    driver_ver: cols[2].to_string(),
                    driver_date: cols[3].to_string(),
                    hw_key: extract_hw_key(&pnp_id),
                    vendor,
                    is_basic_display: is_basic,
                    online_hint: String::new(),
                });
            }
            Some("PROB") if cols.len() >= 5 => {
                let pnp_id = cols[4].to_string();
                snap.problems.push(ProblemDev {
                    name: if cols[1].is_empty() { "Unknown Device".into() } else { cols[1].to_string() },
                    class_name: if cols[2].is_empty() { "System".into() } else { cols[2].to_string() },
                    err_code: cols[3].parse::<u32>().unwrap_or(28),
                    hw_key: extract_hw_key(&pnp_id),
                    online_hint: String::new(),
                });
            }
            _ => {}
        }
    }
    snap
}

pub fn count_backup_infs() -> usize {
    count_infs_in_dir(Path::new(BACKUP_DIR))
}

fn count_infs_in_dir(dir: &Path) -> usize {
    let mut total = 0usize;
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            total += count_infs_in_dir(&p);
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("inf")) {
            total += 1;
        }
    }
    total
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

/// Scans motherboard/laptop model, CPU, GPU drivers, and PnP error devices via CIM.
pub fn scan_hardware_snapshot() -> Result<DriverSnapshot, String> {
    let ps = r#"
$ErrorActionPreference = 'SilentlyContinue'
$cs = Get-CimInstance Win32_ComputerSystem | Select-Object -First 1 Manufacturer,Model
$cpu = Get-CimInstance Win32_Processor | Select-Object -First 1 Name,NumberOfCores,NumberOfLogicalProcessors
$m = ("{0} {1}" -f $cs.Manufacturer, $cs.Model) -replace '\|',' '
$c = ("{0} ({1}C/{2}T)" -f $cpu.Name, $cpu.NumberOfCores, $cpu.NumberOfLogicalProcessors) -replace '\|',' '
Write-Output ("SYS|{0}|{1}" -f $m.Trim(), $c.Trim())
Get-CimInstance Win32_VideoController | ForEach-Object {
    $d = if ($_.DriverDate) { $_.DriverDate.ToString('yyyy-MM-dd') } else { '-' }
    $n = ($_.Name -replace '\|',' ')
    $v = ($_.DriverVersion -replace '\|',' ')
    $p = ($_.PNPDeviceID -replace '\|',' ')
    Write-Output ("GPU|{0}|{1}|{2}|{3}" -f $n, $v, $d, $p)
}
Get-CimInstance Win32_PnPEntity | Where-Object { $_.ConfigManagerErrorCode -ne 0 } | ForEach-Object {
    $n = ($_.Name -replace '\|',' ')
    $cl = ($_.PNPClass -replace '\|',' ')
    $p = ($_.PNPDeviceID -replace '\|',' ')
    Write-Output ("PROB|{0}|{1}|{2}|{3}" -f $n, $cl, $_.ConfigManagerErrorCode, $p)
}
"#;
    let raw = run_ps(ps)?;
    Ok(parse_cim_snapshot(&raw, count_backup_infs()))
}

/// Queries Microsoft Update Catalog HTML for a hardware ID (`PCI\VEN_...&DEV_...`) to find the top WHQL driver title & date.
pub fn lookup_catalog_title(hw_key: &str) -> Option<String> {
    if hw_key.trim().is_empty() {
        return None;
    }
    let escaped = hw_key.replace('\'', "");
    let ps = format!(
        r#"
$q = [uri]::EscapeDataString('{escaped}')
$r = Invoke-WebRequest -UseBasicParsing -TimeoutSec 8 "https://www.catalog.update.microsoft.com/Search.aspx?q=$q"
if ($r.Content -match '(?s)<tr[^>]+id="[^"]+?_R0"[^>]*>(.*?)</tr>') {{
    $row = $matches[1]
    $cells = [regex]::Matches($row, '<td[^>]*>(.*?)</td>') | ForEach-Object {{
        ([regex]::Replace($_.Groups[1].Value, '<[^>]+>', ' ') -replace '\s+', ' ').Trim()
    }}
    if ($cells.Count -ge 6) {{
        Write-Output ("$($cells[1]) [$($cells[4]) / v$($cells[5])]")
    }} elseif ($cells.Count -ge 2) {{
        Write-Output $cells[1]
    }}
}}
"#
    );
    run_ps(&ps).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Opens official vendor driver download / Microsoft Update Catalog search page for the primary GPU or system model.
pub fn best_vendor_url(snap: &DriverSnapshot) -> String {
    if let Some(gpu) = snap.gpus.first() {
        match gpu.vendor {
            "NVIDIA" => return "https://www.nvidia.com/Download/index.aspx".into(),
            "AMD" => return "https://www.amd.com/en/support/download/drivers.html".into(),
            "Intel" => return "https://www.intel.com/content/www/us/en/download-center/home.html".into(),
            _ if !gpu.hw_key.is_empty() => {
                let enc = url_encode_basic(&gpu.hw_key);
                return format!("https://www.catalog.update.microsoft.com/Search.aspx?q={enc}");
            }
            _ => {}
        }
    }
    let q = url_encode_basic(&format!("{} drivers", snap.system_model));
    format!("https://www.google.com/search?q={q}")
}

fn url_encode_basic(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Refreshes online catalog hints on top of an existing hardware snapshot.
pub fn enrich_online_catalog(snap: &mut DriverSnapshot) -> usize {
    let mut found = 0usize;
    for gpu in &mut snap.gpus {
        if !gpu.hw_key.is_empty() {
            if let Some(title) = lookup_catalog_title(&gpu.hw_key) {
                gpu.online_hint = title;
                found += 1;
            } else {
                gpu.online_hint = "No exact WHQL catalog hit (try Vendor Support)".into();
            }
        }
    }
    for prob in snap.problems.iter_mut().take(3) {
        if !prob.hw_key.is_empty()
            && let Some(title) = lookup_catalog_title(&prob.hw_key)
        {
            prob.online_hint = title;
            found += 1;
        }
    }
    found
}

/// Temporarily unlocks Windows Update to search/download/install **Driver-only** WHQL updates via `Microsoft.Update.Session`,
/// then restores the Permanent Windows Update Lock immediately inside `try { ... } finally { ... }`.
pub fn temp_wu_install_drivers(relock_wu_after: bool) -> Result<String, String> {
    let relock = if relock_wu_after { "1" } else { "0" };
    let ps = format!(
        r#"
$ErrorActionPreference = 'Stop'
$relock = {relock}
try {{
    reg add "HKLM\SYSTEM\CurrentControlSet\Services\wuauserv" /v Start /t REG_DWORD /d 3 /f | Out-Null
    reg delete "HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate" /v ExcludeWUDriversInQualityUpdate /f 2>$null | Out-Null
    reg delete "HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate" /v DoNotConnectToWindowsUpdateInternetLocations /f 2>$null | Out-Null
    Start-Service wuauserv -ErrorAction SilentlyContinue
    pnputil /scan-devices | Out-Null
    $sess = New-Object -ComObject Microsoft.Update.Session
    $searcher = $sess.CreateUpdateSearcher()
    $res = $searcher.Search("IsInstalled=0 and Type='Driver'")
    if ($res.Updates.Count -eq 0) {{
        Write-Output "DRIVER_OK|0|All detected drivers are already up to date in Microsoft Catalog."
        return
    }}
    $toDl = New-Object -ComObject Microsoft.Update.UpdateColl
    foreach ($u in $res.Updates) {{ $null = $toDl.Add($u) }}
    $dl = $sess.CreateUpdateDownloader()
    $dl.Updates = $toDl
    $null = $dl.Download()
    $toInst = New-Object -ComObject Microsoft.Update.UpdateColl
    foreach ($u in $toDl) {{ if ($u.IsDownloaded) {{ $null = $toInst.Add($u) }} }}
    if ($toInst.Count -eq 0) {{
        Write-Output ("DRIVER_OK|0|Found $($res.Updates.Count) driver(s), none downloaded (check internet connection).")
        return
    }}
    $inst = $sess.CreateUpdateInstaller()
    $inst.Updates = $toInst
    $ir = $inst.Install()
    Write-Output ("DRIVER_OK|$($toInst.Count)|Installed $($toInst.Count) WHQL driver package(s) (ResultCode=$($ir.ResultCode), Reboot=$($ir.RebootRequired)).")
}} finally {{
    if ($relock -eq 1) {{
        Stop-Service wuauserv -Force -ErrorAction SilentlyContinue
        reg add "HKLM\SYSTEM\CurrentControlSet\Services\wuauserv" /v Start /t REG_DWORD /d 4 /f | Out-Null
        reg add "HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate" /v ExcludeWUDriversInQualityUpdate /t REG_DWORD /d 1 /f | Out-Null
        reg add "HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate" /v DoNotConnectToWindowsUpdateInternetLocations /t REG_DWORD /d 1 /f | Out-Null
    }}
}}
"#
    );
    let out = run_ps(&ps)?;
    if let Some(rest) = out.lines().find_map(|l| l.strip_prefix("DRIVER_OK|")) {
        let msg = rest.split_once('|').map(|x| x.1).unwrap_or(rest);
        Ok(msg.to_string())
    } else if out.is_empty() {
        Ok("Driver scan completed.".into())
    } else {
        Ok(out)
    }
}

/// Exports all 3rd-party `.inf` drivers offline to `C:\YuukaaDriversBackup`.
pub fn backup_drivers_offline() -> Result<String, String> {
    let dir = Path::new(BACKUP_DIR);
    fs::create_dir_all(dir).map_err(|e| format!("create {BACKUP_DIR}: {e}"))?;
    let out = Command::new("dism")
        .args(["/online", "/export-driver", &format!("/destination:{BACKUP_DIR}")])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("dism: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let std_o = String::from_utf8_lossy(&out.stdout).trim().to_string();
        return Err(if err.is_empty() { std_o } else { err });
    }
    let cnt = count_backup_infs();
    Ok(format!("Backed up {cnt} driver .inf package(s) to {BACKUP_DIR}."))
}

/// Installs backed-up `.inf` drivers from `C:\YuukaaDriversBackup`.
pub fn restore_drivers_offline() -> Result<String, String> {
    if count_backup_infs() == 0 {
        return Err(format!("No .inf drivers found in {BACKUP_DIR}."));
    }
    let out = Command::new("pnputil")
        .args(["/add-driver", &format!(r"{BACKUP_DIR}\*.inf"), "/subdirs", "/install"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("pnputil: {e}"))?;
    let msg = String::from_utf8_lossy(&out.stdout);
    let last_line = msg.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("Drivers imported");
    if !out.status.success() && out.status.code() != Some(3010) {
        return Err(last_line.trim().to_string());
    }
    Ok(format!("Offline driver restore finished: {}", last_line.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_pci_ven_dev_cleanly() {
        assert_eq!(
            extract_hw_key(r"PCI\VEN_1002&DEV_6900&SUBSYS_12341043&REV_C1\4&123456&0&0008"),
            r"PCI\VEN_1002&DEV_6900"
        );
        assert_eq!(
            extract_hw_key(r"PCI\VEN_10DE&DEV_2882&SUBSYS_0000"),
            r"PCI\VEN_10DE&DEV_2882"
        );
        assert_eq!(extract_hw_key("ROOT\\BASICDISPLAY\\0000"), "ROOT\\BASICDISPLAY\\0000");
    }

    #[test]
    fn classifies_gpu_vendors_and_basic_display() {
        assert_eq!(classify_gpu_vendor("NVIDIA GeForce RTX 4060", r"PCI\VEN_10DE&DEV_2882"), ("NVIDIA", false));
        assert_eq!(classify_gpu_vendor("AMD Radeon(TM) R5 Graphics", r"PCI\VEN_1002&DEV_9874"), ("AMD", false));
        assert_eq!(classify_gpu_vendor("Microsoft Basic Display Adapter", "ROOT\\DISPLAY"), ("Basic", true));
    }

    #[test]
    fn parses_cim_snapshot_lines() {
        let sample = "\
SYS|ASUSTeK COMPUTER INC. X555BP|AMD A9-9420 RADEON R5 (2C/2T)
GPU|Microsoft Basic Display Adapter|10.0.26100.1|2006-06-21|PCI\\VEN_1002&DEV_98E4&SUBSYS_1234
PROB|Realtek 8821AE Wireless LAN 802.11ac PCI-E NIC|Net|28|PCI\\VEN_10EC&DEV_8821&SUBSYS_0000
";
        let snap = parse_cim_snapshot(sample, 14);
        assert_eq!(snap.system_model, "ASUSTeK COMPUTER INC. X555BP");
        assert!(snap.has_basic_display_warn);
        assert_eq!(snap.gpus.len(), 1);
        assert_eq!(snap.gpus[0].hw_key, r"PCI\VEN_1002&DEV_98E4");
        assert_eq!(snap.problems.len(), 1);
        assert_eq!(snap.problems[0].err_code, 28);
        assert_eq!(snap.backup_inf_count, 14);
    }
}
