# WinRust Yuukaa (`yuukaawinrust-project`)

> **Native Win32 Windows Shell & Utilities in Pure Rust** — no .NET, no Electron, no WebView2, no telemetry.
> Customized and extended by **Azis Maulana (Yuukaa Developer)**.

---

## Why WinRust Yuukaa? (Very Low RAM vs Stock Windows)

Stock Windows components (`explorer.exe`, Windows Search, Task Manager, Edge/WebView2 panels) consume hundreds of megabytes of RAM. Every application in **WinRust Yuukaa** is compiled natively to Win32 machine code in Rust:

| Component | Stock Windows / Typical App | WinRust Yuukaa (Native Rust) | Binary Size |
|---|---|---|---|
| **Desktop Shell & Taskbar** (`topbar` + `rust-explorer`) | `explorer.exe` (~366 MB RAM) | ~46 MB RAM total shell | 1.68 MB + 7.24 MB |
| **Task Manager** (`rtaskmgr-win32`) | Windows Taskmgr | ~21 MB RAM | 1.46 MB |
| **System Cleaner & Booster + HUD + VRAM Focus** (`YuukaaCleaner`) | CCleaner / Electron tools (100–300 MB) | ~13.9 MB RAM | 0.59 MB |
| **Security Scanner & Live Shield** (`YuukaaGuard`) | Heavy 3rd-party AV suites (150–400 MB) | ~12–25 MB RAM (Bloom Index) | 0.70 MB |
| **Control Center & Windows Tweaks** (`YuukaaToolbox`) | Heavy all-in-one tweak suites | ~8 MB Win32 GDI (`+crt-static`) | 0.50 MB |
| **USB Bootable Flasher "Adem" Mode** (`YuukaaUSBWriter`) | Rufus + manual thermal copy | ~8 MB Win32 GDI (`+crt-static`) | 0.45 MB |
| **Live Scene Wallpaper** (`WinnYuukUI --scene`) | Wallpaper Engine / WebView | ~11.7 MB RAM | 1.13 MB |
| **Snipping Tool + Print** (`YuukaaSnip`) | Windows Snipping Tool | Lightweight Win32 GDI | 0.40 MB |
| **Disk Health SMART** (`YuukaaDiskHealth`) | CrystalDiskInfo / Heavy GUIs | Lightweight Win32 IOCTL | 0.29 MB |

---

## Supported Operating Systems

- **Windows 10 & Windows 11 (64-bit / x64)** — **Full Support** (all Yuukaa Suite apps, `YuukaaToolbox`, `WinnYuukUI`, and `WinRust-Custom` shell/system replacements).
- **Windows 10 & Windows 11 (32-bit / x86)** — Supported for **`YuukaaToolbox`** (`YuukaaToolbox-Installer-x86.msi` & `YuukaaToolbox-Travel-x86.zip`) and **`WinnYuukUI`** (`WinnYuukUI-Installer-x86.msi` & `WinnYuukUI-Travel-x86.zip`). Core `WinRust` shell/explorer components require 64-bit Windows (`x64`).

---

## What We Built & What You Can Install

### 1. Custom Yuukaa Applications
- **`YuukaaCleaner.exe`** (`plugins/yuukaa-cleaner`):
  - **Analyze & Clean**: User/Windows Temp, safe Browser Caches (keeps logins/cookies), NVIDIA unpacked drivers & downloader cache, DirectX shader cache, Crash Dumps, Windows Update cache, Recycle Bin.
  - **Smart Drive Analyzer**: Select any partition (`C:`, `D:`, `E:`, `F:`, `G:`, etc.) with live streaming results & progress bar to find safe-to-delete junk while skipping protected Windows folders.
  - **Optimize & Defrag**: Auto-detects **SSD/NVMe** (runs **TRIM**) vs **HDD** (runs **Defrag**), plus DNS Flush & DISM WinSxS cleanup.
  - **App Sleeper**: Windows Eco Mode (EcoQoS) & protected process Suspend/Resume (`NtSuspendProcess`/`NtResumeProcess`) with automatic wake-on-exit.
  - **Game Booster + HUD Overlay (`v0.2.4`)**: Reversible High Performance power plan, standby memory purge (avoids Alt+Tab working-set page faults), instant Alt+Tab foreground wake, and a compact top-right performance HUD (`FPS`, `CPU % / Temp`, `RAM`, `GPU % & Temp`) supporting both RivaTuner (`RTSSSharedMemoryV2`) / MSI Afterburner / HWiNFO shared memory and native anti-cheat-safe click-through overlay (NVML + ETW `DxgKrnl`).
  - **Dynamic VRAM Focus (`v0.2.5`)**: Universal **NVIDIA / AMD / Intel** per-process Dedicated & Shared VRAM monitor (`DXGI` + `PDH`), cross-process GPU scheduling prioritization (`D3DKMTSetProcessSchedulingPriorityClass`), optional background window minimize / Live Wallpaper pause, automatic Alt+Tab browser wake without crashing tabs, and `Auto-Follow` switching when launching another game.
  - **System Tray Mode**: Installed version minimizes to System Tray on close with right-click quick actions (*Open*, *Quick Trim RAM*, *Game Boost*, *Wake All*, *Exit*).
- **`WinnYuukUI.exe` — WinnYuuk Custom UI** (`plugins/winnyuuk-ui`):
  - **Live Video & Scene Wallpaper**: Hardware-decoded `.mp4`/`.mkv`/`.webm`/`.wmv` via `rs-wallpaper.exe`, plus Wallpaper Engine `scene.pkg` extraction for both embedded `TEXB0004` 4K MP4 videos and static PNG/JPG artwork with animated sway + live Day/Date/Clock (`--scene`, pauses under fullscreen/maximized windows).
  - **Icon Customizer & Beautifier**: Replace Desktop icons (*This PC*, *Recycle Bin*, *User Files*, *Network*) & Folder icons (`desktop.ini` + `SPI_SETICONS` refresh), Dark/Light Mode, Transparency, Taskbar Alignment, and Desktop Icon visibility.
  - **System Tray Mode**: Both Installer and TravelPack builds minimize to System Tray on close with right-click wallpaper, Dark/Light mode, desktop icon, and Exit controls.
- **`YuukaaSnip.exe`** (`plugins/yuukaa-snip`): Region Snip, Fullscreen, 3s Delay, Clipboard Copy, Save PNG, and direct Windows Printer output.
- **`YuukaaDiskHealth.exe`** (`plugins/yuukaa-disk-health`): Detects NVMe SSD, SATA SSD, and SATA HDD physical drives via Win32 SMART/NVMe IOCTLs (Health %, Temperature, Power-On Hours, Data Written, Errors).
- **`YuukaaGuard.exe`** (`plugins/yuukaa-guard`, `v0.1.2`): Lightweight Pure-Rust security companion replacing heavy background AV overhead when paired with `--tray --shield` — disk/partition selector (`C:`, `D:`, `E:`, `F:`, `G:`, `ALL`) for Quick Drive & Deep Full Scan, free **TweetFeed + ThreatView** public threat feed sync (`api.tweetfeed.live` + `threatview.io`), official **ClamAV** `freshclam` / `.cvd`/`.hdb`/`.hsb`/`.mdb`/`.json` & **MalwareBazaar** (`Auth-Key`) indexer (`yuukaadb.bin` + <= 8 MB Bloom filter), Windows CNG hashing, PE header/entropy/`RWX` & `WinVerifyTrust` signature inspection, `ReadDirectoryChangesW` Live Folder Shield with fullscreen game auto-pause + idle `TIMER_ANIM` pause, Startup/Process audit, and reversible XOR Quarantine.
- **`YuukaaToolbox.exe`** (`plugins/yuukaa-toolbox`, `v0.1.2`, **x86 & x64**): Standalone Pure-Rust Windows Control Center & Tweak Hub (`+crt-static`, no `VCRUNTIME140.dll` required) — reversible **Windows Update Lock**, **Wi-Fi / WLAN & Location Permission** fix for 24H2+, **Static UI Mode** (1-click zero animations + Win 7/10 `DragFullWindows=0` outline drag), **Drivers & Hardware Tab** (CIM model/CPU/GPU scanner, `Microsoft Basic Display Adapter` warning, Microsoft Update Catalog online lookup by Hardware ID, 1-click **Temp-WU Driver-Only Auto-Install** + automatic relock, and offline `.inf` Backup/Restore), **Tamper-aware Defender** toggle, **Permanent Rust Shell**, **Power Plan** & **Hibernation**, **App Launcher**, and **`winget` Quick Install**.
- **`YuukaaUSBWriter.exe`** (`plugins/yuukaa-usb-writer`, `v0.1.0`): Thermal-safe Pure-Rust USB ISO flasher (**"Rufus Versi Adem"**) — strict non-system `BusType == USB` safety guard, **Dual Partition (`32 GB FAT32 Boot + NTFS Data/Games`)**, **Single FAT32**, and **Copy / Verify Only**, plus rate-limited **`Adem (~10 MB/s + Jeda)`**, **`Seimbang`**, and **`Cepat`** cooling profiles with CNG SHA-256 verification.

### 2. Customized WinRust Shell & Core Replacements (`WinRust-Custom.exe`)
- **`topbar.exe`**: Customizable Windows 11/Dock taskbar with Static UI zero-frame mode (`SPI_GETCLIENTAREAANIMATION` / `static-ui.txt`), paused charging/hover timers, fullscreen `LANG_TIMER` skip on low-core CPUs, and reserved work-area on Floating Dock.
- **`rust-explorer.exe`**: Fast tabbed File Explorer replacement (folder-scoped search inside subfolders, global search at drive roots, default single-window tabs with instant `/select` direct handoff from browsers/apps, and New Tab opening Home).
- **`rtaskmgr-win32.exe`**: Fast native Task Manager (patched search box without inner border artifacts).
- **`rust-search` (`rs.exe`)**, **`wiztree.exe`**, **`photoview.exe`**, **`rust-settings.exe`**, **`wintools.exe`**, **`rs-du.exe`**, **`debloat.exe`**, **`purge.exe`**.
- **Standalone Security**: Upstream auto-updater disabled (`src/update/mod.rs`), 100% compiled locally from audited source.

---

## Distribution Structure (`dist/`)

The release files are cleanly separated into **Installer** and **TravelPack (Portable)**:

### `dist/Installer/` (For Permanent Installation + Start Menu Shortcuts + EULA)
- **`YuukaaSuite-Installer-x64.msi`** — Installs `YuukaaCleaner`, `YuukaaGuard`, `YuukaaSnip`, `YuukaaDiskHealth`, `rust-explorer`, and `WinRust-Custom` (`x64`).
- **`YuukaaToolbox-Installer-x64.msi`** — Installs standalone `Yuukaa Toolbox` (`64-bit x64`, auto-upgrade & EULA).
- **`YuukaaToolbox-Installer-x86.msi`** — Installs standalone `Yuukaa Toolbox` (`32-bit x86`, auto-upgrade & EULA).
- **`WinnYuukUI-Installer-x64.msi`** — Installs `WinnYuuk Custom UI` + `rs-wallpaper.exe` (`x64`, auto-upgrade & remembers install folder).
- **`WinnYuukUI-Installer-x86.msi`** — Installs `WinnYuuk Custom UI` (`32-bit x86`).
- **`WinRust-Custom.exe`** — Interactive WinRust shell/component installer & uninstaller (`x64`).

### `dist/TravelPack/` (Portable — No Installation Required)
- **`YuukaaSuite-Portable-x64.zip`** — Portable `YuukaaCleaner`, `YuukaaGuard`, `YuukaaSnip`, `YuukaaDiskHealth`, `rust-explorer`.
- **`YuukaaToolbox-Travel-x64.zip`** — Portable `YuukaaToolbox.exe` (`64-bit x64`).
- **`YuukaaToolbox-Travel-x86.zip`** — Portable `YuukaaToolbox.exe` (`32-bit x86`).
- **`YuukaaUSBWriter-Travel-x64.zip`** — Portable `YuukaaUSBWriter.exe` (`64-bit x64`, "Rufus Versi Adem").
- **`WinnYuukUI-Travel-x64.zip`** — Portable `WinnYuukUI.exe` + `rs-wallpaper.exe` (`x64`).
- **`WinnYuukUI-Travel-x86.zip`** — Portable `WinnYuukUI.exe` (`32-bit x86`).

---

## Building from Source

```powershell
# Check workspace
cargo check --workspace

# Build Yuukaa Suite apps (x64)
cargo build --release -p yuukaa-cleaner -p yuukaa-snip -p yuukaa-disk-health -p winnyuuk-ui

# Build full WinRust-Custom installer + all plugins
powershell -ExecutionPolicy Bypass -File scripts\build-all.ps1
```

---

## Attribution & License

This project is inspired by and forked from **[Lemxy/WinRust](https://github.com/Lemxy/WinRust)**.
All original WinRust components remain under their original **MIT OR Apache-2.0** dual license (see `LICENSE-MIT` and `LICENSE-APACHE`).
