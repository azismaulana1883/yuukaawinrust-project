<p align="center"><img src="assets/logo.svg" alt="YuukaaWinRust" width="128"></p>

<h1 align="center">YuukaaWinRust Project</h1>

<p align="center">
  <b>Windows 10 / 11 Utilities, Custom UI & Shell Replacement dalam Native Rust — Super Ringan, Tanpa Bloat.</b><br>
  Terinspirasi & dibangun di atas <a href="https://github.com/Lemxy/WinRust">Lemxy/WinRust</a>, dengan tambahan aplikasi custom <b>YuukaaSuite</b> & <b>WinnYuuk Custom UI</b> oleh <b>Azis Maulana (Yuukaa Developer)</b>.
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011%20(x64%20%26%20x86)-0078D4?style=for-the-badge&logo=windows" alt="Windows 10 | 11">
  <img src="https://img.shields.io/badge/Built%20with-Native%20Rust%20%26%20Win32-B7410E?style=for-the-badge&logo=rust&logoColor=white" alt="Rust">
  <img src="https://img.shields.io/badge/No%20.NET-No%20Electron-6E5494?style=for-the-badge" alt="No .NET, No Electron">
  <a href="https://github.com/azismaulana1883/yuukaawinrust-project/releases/latest"><img src="https://img.shields.io/github/v/release/azismaulana1883/yuukaawinrust-project?style=for-the-badge&color=22C55E" alt="Latest Release"></a>
</p>

---

## 💻 Dukungan Sistem Operasi (Windows 10 & Windows 11)

Ya, **project ini mendukung penuh Windows 10 dan Windows 11**:
- **Windows 10 & Windows 11 (64-bit / x64)**: Mendukung seluruh aplikasi di **YuukaaSuite**, **WinRust Custom**, dan **WinnYuuk Custom UI (x64)**.
- **Windows 10 & Windows 11 (32-bit / x86)**: Tersedia paket khusus **WinnYuuk Custom UI (x86)** dalam bentuk Installer (`.msi`) maupun Travel Pack (`.zip`).
- **Per-Monitor DPI Awareness V2**: Seluruh UI custom (`YuukaaCleaner`, `YuukaaDiskHealth`, `YuukaaSnip`, `WinnYuukUI`) sudah mendukung scaling layar modern Windows 10/11 agar tetap tajam di monitor HiDPI.
- **Tanpa Dependensi Tambahan**: Dibangun 100% menggunakan **Native Win32 API (`windows-sys`)** — tidak memerlukan .NET Runtime, Visual C++ Redistributable terpisah, Electron, maupun WebView2.

---

## 🪶 Penggunaan RAM yang Sangat Ringan Dibanding Windows Aslinya

Seluruh komponen di-compile dengan optimasi ukuran & performa (`opt-level = "s"`, `lto = true`, `codegen-units = 1`, `panic = "abort"`, `strip = true`), sehingga jauh lebih hemat RAM dibanding komponen bawaan Windows:

| Komponen | Windows Asli | YuukaaWinRust / WinRust | Keunggulan |
|---|---|---|---|
| **Shell & Taskbar** | `explorer.exe` (~366 MB+ RAM) | `topbar` + `reshell` (**~46 MB RAM**) | Menghemat ratusan MB RAM saat idle |
| **File Manager** | Windows Explorer (lambat & berat) | `rust-explorer` (buka folder ~60 ms vs ~420 ms) | Multi-tab, copier paralel SSD, engine ZIP/7z bawaan |
| **Cleaner & Booster** | Aplikasi pihak ketiga / Electron (150–400 MB) | `YuukaaCleaner` (~520 KB binary, RAM belasan MB) | App Sleeper, Game Booster, RAM standby trimmer |
| **Snipping Tool** | Snipping Tool UWP / WinUI (~80–150 MB) | `YuukaaSnip` (~418 KB binary, RAM < 10 MB) | Capture cepat, Save PNG, Copy, & Direct Print |
| **Disk Health** | Software SMART berat / beriklan | `YuukaaDiskHealth` (~300 KB binary, RAM < 10 MB) | Baca SMART NVMe / SATA SSD / HDD langsung via IOCTL |
| **Custom UI & Wallpaper** | Wallpaper Engine / Rainmeter (ratusan MB) | `WinnYuukUI` + `rs-wallpaper` (~1.2 MB) | Live video wallpaper, icon customizer & beautifier |

---

## 🛠️ Apa Saja yang Sudah Kita Buat

### 1. Aplikasi Custom Baru (`YuukaaSuite` & `WinnYuukUI`)
1. **`YuukaaCleaner`** (`plugins/yuukaa-cleaner`)
   - **Cleaner**: Pembersih file sampah, cache sistem, dan temporary files.
   - **Optimize**: Analisis dan optimasi drive.
   - **App Sleeper**: Menidurkan / menghentikan sementara proses background yang memakan RAM & CPU.
   - **Game Booster**: Mode booster dengan pemantauan penggunaan RAM real-time.
2. **`YuukaaDiskHealth`** (`plugins/yuukaa-disk-health`)
   - Monitor kesehatan **NVMe, SATA SSD, dan HDD** secara langsung melalui Windows Storage IOCTL / SMART.
   - Menampilkan status kesehatan, suhu, kapasitas, dan detail atribut drive.
3. **`YuukaaSnip`** (`plugins/yuukaa-snip`)
   - Snipping Tool native Win32 yang sangat cepat: **Region**, **Fullscreen**, dan **Delay 3s**.
   - Mendukung **Copy to Clipboard**, **Save PNG**, dan **Direct Print** ke printer.
4. **`WinnYuuk Custom UI` (`WinnYuukUI`)** (`plugins/winnyuuk-ui`)
   - **Live Video Wallpaper** (terintegrasi dengan `rs-wallpaper`).
   - **Desktop Icon Customizer** & **Windows Beautifier** dengan preview tema.
   - Tersedia untuk arsitektur **x64 (64-bit)** dan **x86 (32-bit)**.

### 2. Modul Inti WinRust (dari Upstream [Lemxy/WinRust](https://github.com/Lemxy/WinRust))
- **`rust-explorer`**: File manager bertab cepat (dilengkapi patch di `plugins/rust-explorer/src/finding.rs`).
- **`topbar` & `reshell`**: Taskbar alternatif super ringan dengan banyak tema (Normal, Terminal, Floating Dock, Tiling, White Road, Ruby, Windows 7/98, hingga Oxid Liquid Glass).
- **`rtaskmgr-win32`**: Task Manager alternatif + Speed Tweaks + Startup/Boot impact analyzer.
- **`rust-settings` & `oxid-settings`**: Pengaturan Windows dalam Rust.
- **`wintools`**: Pengganti ringan untuk Notepad, Calculator, Regedit, Event Viewer, Device Manager, Disk Management, dan Media Player.
- **`rs-du` & `wiztree`**: Analisis penggunaan ruang disk super cepat.
- **`photoview`**: Penampil gambar instan.
- **`rs-wallpaper`**: Engine pemutar wallpaper video ringan.
- **`debloat` & `purge`**: Menonaktifkan telemetri, Copilot, Recall, dan menghapus bloatware bawaan Windows.
- *Catatan*: Auto-update ke repo upstream dimatikan di `src/update/mod.rs` agar build custom tetap stabil dan standalone.

---

## 📂 Struktur Folder yang Sudah Dirapikan (`dist/`)

Folder distribusi kini dipisahkan dengan rapi antara **Installer** dan **Travel Pack (Portable)**:

```text
dist/
├── Installer/                          # Paket Installer (.exe & .msi) siap pasang ke sistem
│   ├── WinRust-Custom.exe              # Installer all-in-one WinRust Custom Suite
│   ├── YuukaaSuite-Installer-x64.msi   # Installer YuukaaCleaner, YuukaaSnip, YuukaaDiskHealth, Yuukaa Explorer
│   ├── WinnYuukUI-Installer-x64.msi    # Installer WinnYuuk Custom UI (64-bit)
│   └── WinnYuukUI-Installer-x86.msi    # Installer WinnYuuk Custom UI (32-bit)
│
└── TravelPack/                         # Paket Portable (tanpa install, langsung jalankan dari folder/USB)
    ├── YuukaaSuite-Portable-x64/       # YuukaaCleaner.exe, YuukaaSnip.exe, YuukaaDiskHealth.exe, rust-explorer.exe
    ├── WinnYuukUI-Travel-x64/          # WinnYuukUI.exe + rs-wallpaper.exe (64-bit)
    ├── WinnYuukUI-Travel-x86/          # WinnYuukUI.exe (32-bit)
    └── WinRust-Apps-Portable-x64/      # Seluruh binary standalone WinRust (topbar, taskmgr, settings, wintools, dll)
```

---

## 📦 Apa Saja yang Bisa Diinstall & Cara Menggunakan

Silakan unduh paket yang Anda butuhkan dari halaman **[GitHub Releases](https://github.com/azismaulana1883/yuukaawinrust-project/releases)**:

### Opsi A — Menggunakan Installer (Direkomendasikan untuk PC Harian)
1. **`YuukaaSuite-Installer-x64.msi`**
   - Menginstall **YuukaaCleaner**, **YuukaaSnip**, **YuukaaDiskHealth**, **Yuukaa Explorer**, dan menyertakan **WinRust-Custom.exe** ke `C:\Program Files\YuukaaSuite\` lengkap dengan shortcut di Start Menu.
2. **`WinnYuukUI-Installer-x64.msi`** (atau **`-x86.msi`** untuk 32-bit)
   - Menginstall **WinnYuuk Custom UI** beserta **rs-wallpaper** ke `C:\Program Files\WinnYuuk Custom UI\` dan menambahkan shortcut Start Menu.
3. **`WinRust-Custom.exe`**
   - Jalankan sebagai Administrator jika ingin mengganti Taskbar/Shell, Task Manager, Search, dan menggunakan fitur Debloat/Purge WinRust. (Semua perubahan shell WinRust bersifat reversible dan bisa dikembalikan lewat tombol Uninstall, kecuali `purge` CLI).

### Opsi B — Menggunakan Travel Pack / Portable (Tanpa Install)
Cocok jika Anda ingin mencoba langsung atau menyimpannya di Flashdisk / SSD eksternal:
1. **`YuukaaSuite-Portable-x64.zip`** — Ekstrak dan langsung jalankan `YuukaaCleaner.exe`, `YuukaaSnip.exe`, `YuukaaDiskHealth.exe`, atau `rust-explorer.exe`.
2. **`WinnYuukUI-Travel-x64.zip`** / **`WinnYuukUI-Travel-x86.zip`** — Ekstrak dan jalankan `WinnYuukUI.exe`.
3. **`WinRust-Apps-Portable-x64.zip`** — Kumpulan seluruh aplikasi standalone WinRust dalam satu paket portable.

> [!NOTE]
> **SmartScreen Warning:** Karena file `.exe` dan `.msi` belum memiliki digital code-signing certificate, Windows SmartScreen mungkin menampilkan peringatan saat pertama kali dijalankan. Klik **More info → Run anyway** jika Anda mengunduh langsung dari halaman Releases resmi repositori ini.

---

## 🔧 Build dari Source Code

Pastikan **Rust Toolchain (MSVC)** sudah terpasang, lalu jalankan di root folder:

```powershell
cargo build --release --workspace
```

Seluruh binary hasil compile akan tersimpan di `target\release\`. File WiX v4 untuk membangun ulang `.msi` tersedia di folder [`installer/`](installer/).

---

## 🙏 Kredit & Lisensi

- **Inspirasi & Base Project**: [Lemxy/WinRust](https://github.com/Lemxy/WinRust) beserta seluruh kontributor WinRust.
- **YuukaaSuite & WinnYuuk Custom UI**: Dikembangkan oleh **Azis Maulana (Yuukaa Developer)** di [azismaulana1883/yuukaawinrust-project](https://github.com/azismaulana1883/yuukaawinrust-project).
- **Lisensi**: Dual-licensed di bawah `MIT` atau `Apache-2.0` (lihat `LICENSE-MIT` dan `LICENSE-APACHE`).
