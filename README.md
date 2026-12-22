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
| **System Cleaner & Booster + HUD** (`YuukaaCleaner`) | CCleaner / Electron tools (100–300 MB) | ~13.9 MB RAM | 0.53 MB |
| **Live Scene Wallpaper** (`WinnYuukUI --scene`) | Wallpaper Engine / WebView | ~11.7 MB RAM | 1.13 MB |
| **Snipping Tool + Print** (`YuukaaSnip`) | Windows Snipping Tool | Lightweight Win32 GDI | 0.40 MB |
| **Disk Health SMART** (`YuukaaDiskHealth`) | CrystalDiskInfo / Heavy GUIs | Lightweight Win32 IOCTL | 0.29 MB |

---

## Supported Operating Systems

- **Windows 10 & Windows 11 (64-bit / x64)** — **Full Support** (all Yuukaa Suite apps, `WinnYuukUI`, and `WinRust-Custom` shell/system replacements).
- **Windows 10 & Windows 11 (32-bit / x86)** — Supported for **`WinnYuukUI`** (`WinnYuukUI-Installer-x86.msi` & `WinnYuukUI-Travel-x86.zip`). Core `WinRust` shell/explorer components require 64-bit Windows (`x64`).

---

## What We Built & What You Can Install

### 1. Custom Yuukaa Applications
- **`YuukaaCleaner.exe`** (`plugins/yuukaa-cleaner`):
  - **Analyze & Clean**: User/Windows Temp, safe Browser Caches (keeps logins/cookies), NVIDIA unpacked drivers & downloader cache, DirectX shader cache, Crash Dumps, Windows Update cache, Recycle Bin.
  - **Smart Drive Analyzer**: Select any partition (`C:`, `D:`, `E:`, `F:`, `G:`, etc.) with live streaming results & progress bar to find safe-to-delete junk while skipping protected Windows folders.
  - **Optimize & Defrag**: Auto-detects **SSD/NVMe** (runs **TRIM**) vs **HDD** (runs **Defrag**), plus DNS Flush & DISM WinSxS cleanup.
  - **App Sleeper**: Windows Eco Mode (EcoQoS) & protected process Suspend/Resume (`NtSuspendProcess`/`NtResumeProcess`) with automatic wake-on-exit.
  - **Game Booster + HUD Overlay (`v0.2.4`)**: Reversible High Performance power plan, standby memory purge (avoids Alt+Tab working-set page faults), instant Alt+Tab foreground wake, and a compact top-right performance HUD (`FPS`, `CPU % / Temp`, `RAM`, `GPU % & Temp`) supporting both RivaTuner (`RTSSSharedMemoryV2`) / MSI Afterburner / HWiNFO shared memory and native anti-cheat-safe click-through overlay (NVML + ETW `DxgKrnl`).
  - **System Tray Mode**: Installed version minimizes to System Tray on close with right-click quick actions (*Open*, *Quick Trim RAM*, *Game Boost*, *Wake All*, *Exit*).
- **`WinnYuukUI.exe` — WinnYuuk Custom UI** (`plugins/winnyuuk-ui`):
  - **Live Video & Scene Wallpaper**: Hardware-decoded `.mp4`/`.mkv`/`.webm`/`.wmv` via `rs-wallpaper.exe`, plus Wallpaper Engine `scene.pkg` extraction for both embedded `TEXB0004` 4K MP4 videos and static PNG/JPG artwork with animated sway + live Day/Date/Clock (`--scene`, pauses under fullscreen/maximized windows).
  - **Icon Customizer & Beautifier**: Replace Desktop icons (*This PC*, *Recycle Bin*, *User Files*, *Network*) & Folder icons (`desktop.ini` + `SPI_SETICONS` refresh), Dark/Light Mode, Transparency, Taskbar Alignment, and Desktop Icon visibility.
  - **System Tray Mode**: Both Installer and TravelPack builds minimize to System Tray on close with right-click wallpaper, Dark/Light mode, desktop icon, and Exit controls.
- **`YuukaaSnip.exe`** (`plugins/yuukaa-snip`): Region Snip, Fullscreen, 3s Delay, Clipboard Copy, Save PNG, and direct Windows Printer output.
- **`YuukaaDiskHealth.exe`** (`plugins/yuukaa-disk-health`): Detects NVMe SSD, SATA SSD, and SATA HDD physical drives via Win32 SMART/NVMe IOCTLs (Health %, Temperature, Power-On Hours, Data Written, Errors).

### 2. Customized WinRust Shell & Core Replacements (`WinRust-Custom.exe`)
- **`topbar.exe`**: Customizable Windows 11/Dock taskbar (patched so Floating Dock reserves screen work-area and never covers maximized browser content).
- **`rust-explorer.exe`**: Fast tabbed File Explorer replacement (folder-scoped search inside subfolders, global search at drive roots, default single-window tabs with instant `/select` direct handoff from browsers/apps, and New Tab opening Home).
- **`rtaskmgr-win32.exe`**: Fast native Task Manager (patched search box without inner border artifacts).
- **`rust-search` (`rs.exe`)**, **`wiztree.exe`**, **`photoview.exe`**, **`rust-settings.exe`**, **`wintools.exe`**, **`rs-du.exe`**, **`debloat.exe`**, **`purge.exe`**.
- **Standalone Security**: Upstream auto-updater disabled (`src/update/mod.rs`), 100% compiled locally from audited source.

---

## Distribution Structure (`dist/`)

The release files are cleanly separated into **Installer** and **TravelPack (Portable)**:

### `dist/Installer/` (For Permanent Installation + Start Menu Shortcuts + EULA)
- **`YuukaaSuite-Installer-x64.msi`** — Installs `YuukaaCleaner`, `YuukaaSnip`, `YuukaaDiskHealth`, `rust-explorer`, and `WinRust-Custom` (`x64`).
- **`WinnYuukUI-Installer-x64.msi`** — Installs `WinnYuuk Custom UI` + `rs-wallpaper.exe` (`x64`, auto-upgrade & remembers install folder).
- **`WinnYuukUI-Installer-x86.msi`** — Installs `WinnYuuk Custom UI` (`32-bit x86`).
- **`WinRust-Custom.exe`** — Interactive WinRust shell/component installer & uninstaller (`x64`).

### `dist/TravelPack/` (Portable — No Installation Required)
- **`YuukaaSuite-Portable-x64.zip`** — Portable `YuukaaCleaner`, `YuukaaSnip`, `YuukaaDiskHealth`, `rust-explorer`.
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
