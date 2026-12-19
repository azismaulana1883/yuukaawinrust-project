# WinRust Yuukaa (WinnYuuk Suite)

Lightweight, native Win32 Windows utilities and shell replacements written in **Rust** — no .NET, no Electron, no telemetry.

Customized and extended by **Azis Maulana (Yuukaa Developer)**.

---

## What's Included

### Custom Yuukaa Applications (`plugins/yuukaa-*`, `plugins/winnyuuk-ui`)
- **`YuukaaCleaner.exe`** (`plugins/yuukaa-cleaner`):
  - **Analyze & Clean**: Temp files, safe browser caches (keeps logins/cookies), NVIDIA unpacked drivers & downloader cache, DirectX shader cache, crash dumps, Windows Update cache, and **Smart Drive Analyzer** (per-partition `C:`/`D:`/`E:`/`F:`/`G:` safe junk scanner).
  - **Optimize & Defrag**: Automatic SSD/NVMe **TRIM** vs HDD **Defrag**, DNS flush, and DISM WinSxS component cleanup.
  - **App Sleeper**: Windows Eco Mode (EcoQoS) and protected process Suspend/Resume (`NtSuspendProcess`/`NtResumeProcess`) with automatic wake-on-exit.
  - **Game Booster**: Reversible High Performance power plan, RAM working-set trim, and background app throttling.
- **`WinnYuukUI.exe` — WinnYuuk Custom UI** (`plugins/winnyuuk-ui`):
  - **Live Video Wallpaper**: Hardware-decoded `.mp4`/`.mkv`/`.webm`/`.wmv` playback via `rs-wallpaper.exe`.
  - **Live Scene Wallpaper**: Built-in `--scene` renderer extracting Wallpaper Engine `scene.pkg` artwork and `Anurati` / `Quicksand` fonts for animated sway + live Day/Date/Clock behind desktop icons.
  - **Icon Customizer & Beautifier**: Desktop CLSID icons, folder `desktop.ini` icons, Dark/Light mode, transparency, taskbar alignment, and desktop icon visibility.
- **`YuukaaSnip.exe`** (`plugins/yuukaa-snip`): Fast native snipping tool (Region, Fullscreen, 3s Delay, Clipboard, Save PNG, and direct Windows Print).
- **`YuukaaDiskHealth.exe`** (`plugins/yuukaa-disk-health`): NVMe, SATA SSD, and SATA HDD SMART health, temperature, power-on hours, and error monitor.

### Modified WinRust Core & Shell Components
- **`rust-explorer.exe`** (`plugins/rust-explorer`): Modified search logic in `finding.rs` so searching inside a subfolder scopes to that folder, while searching at a drive root (`G:\`) searches globally.
- **`WinRust-Custom.exe`** (`src/`): Standalone custom installer/launcher with upstream auto-updater disabled (`src/update/mod.rs`).
- Core WinRust components: `topbar`, `rust-search`, `rtaskmgr-win32`, `rs-du`, `rs-shell`, `rs-wallpaper`, `wiztree`, `photoview`, `rust-settings`, `wintools`, `oxid-settings`, `debloat`, `purge`, `ReShell`, and `common`.

---

## Building from Source

```powershell
# Full workspace check
cargo check --workspace

# Build Yuukaa suite apps (x64)
cargo build --release -p yuukaa-cleaner -p yuukaa-snip -p yuukaa-disk-health -p winnyuuk-ui

# Build WinRust-Custom installer & all plugins
powershell -ExecutionPolicy Bypass -File scripts\build-all.ps1
```

---

## Attribution & License

This project is a customized fork inspired by and built upon **[Lemxy/WinRust](https://github.com/Lemxy/WinRust)**.
All original WinRust components remain under their original **MIT OR Apache-2.0** dual license (see `LICENSE-MIT` and `LICENSE-APACHE`).
