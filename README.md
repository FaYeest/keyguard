# KeyGuard — Laptop Keyboard Manager

[![KeyGuard CI/CD](https://github.com/FaYeest/keyguard/actions/workflows/ci-cd.yml/badge.svg)](https://github.com/FaYeest/keyguard/actions/workflows/ci-cd.yml)
[![Latest Release](https://img.shields.io/github/v/release/FaYeest/keyguard?label=Release)](https://github.com/FaYeest/keyguard/releases/latest)

**KeyGuard** (`keyguard.exe`) is a native Windows desktop utility written in Rust (`iced` + Win32 APIs) for safely identifying, temporarily disabling, and restoring laptop internal and external keyboards—without leaving you locked out of Windows.

> **Bahasa Indonesia:** Dokumentasi lengkap dalam Bahasa Indonesia tersedia di bagian kedua dokumen ini ([lompat ke versi Bahasa Indonesia](#keyguard--pengelola-keyboard-laptop-bahasa-indonesia)).

---

## English

### Overview

Laptop users with a malfunctioning internal keyboard (stuck or phantom keys) often plug in an external USB or Bluetooth keyboard and need to disable the built-in keyboard cleanly. Doing this manually in Device Manager or ad-hoc scripts is error-prone: Windows lists multiple generic `HID Keyboard Device` entries, hides phantom devices alongside active ones, and on Windows 11 22H2+ marks internal PS/2 / ACPI keyboards as critical input devices that require `pnputil /disable-device ... /force`.

KeyGuard provides a fast, high-contrast, single-executable GUI designed around **zero-lockout safety** and **zero-ambiguity device identification**.

### Improvements Over `legacy/Keyboard-Internal-Manager-v2.bat`

The original batch wrapper (archived in [`legacy/Keyboard-Internal-Manager-v2.bat`](legacy/Keyboard-Internal-Manager-v2.bat)) decoded a Base64 PowerShell script into `%TEMP%` and executed `Invoke-Expression` inside a console menu. KeyGuard replaces it completely:

| Area | Legacy `.bat` Script | KeyGuard (`keyguard.exe`) |
| --- | --- | --- |
| **Runtime & Packaging** | `.bat` + Base64 temp file + `powershell.exe` + `Invoke-Expression` | Native compiled Rust GUI (`windows_subsystem = "windows"`), single `.exe`, custom multi-res icon, embedded `requireAdministrator` & `PerMonitorV2` DPI manifest, zero flashing consoles |
| **Keyboard Discovery** | `Get-PnpDevice` listing all phantom/disconnected keyboards together | Native Win32 SetupAPI / CfgMgr32 enumeration; hides disconnected phantom keyboards by default (with toggle) and resolves parent USB product names (e.g., `Keychron K2 Pro` instead of generic `HID Keyboard Device`) |
| **Physical Identification** | Manual guesswork from `ACPI\` / `HID\` instance IDs | Live **Press-any-key highlight** via focused-only Win32 Raw Input (`RID_HEADER`) plus persistent custom aliases |
| **Hotplug Awareness** | Manual menu refresh only | Automatic real-time refresh via native `CM_Register_Notification` (debounced) |
| **Anti-Lockout Protection** | Typed prompt only; no recovery if you disabled the wrong device | Live active-keyboard counter, adaptive confirmation modal (extra last-keyboard warning + quick **OSK** launch + typed `DISABLE`), **15-second auto-revert countdown**, and **window close-guard** |
| **Exit Code `3010` Handling** | Treated as generic failure | Detects `ERROR_SUCCESS_REBOOT_REQUIRED`, skips countdown, shows **Pending Restart** status with **Undo (Enable Back)** and guarded **Restart Windows** |
| **Recovery & Auditability** | Re-run script and re-select device number manually | **History & Restore** tab tagging *Disabled by KeyGuard* vs *Disabled externally*, **1-Click Restore All**, and **Export JSON / TXT** diagnostics |
| **UX & Localization** | Indonesian console text only | Bilingual **English / Bahasa Indonesia** (auto-detected + instant toggle) and **System / Light / Dark** WCAG-AA themes |

### Safety & Privacy Guarantees

1. **Anti-Lockout Guards & Last-Keyboard Protection**
   - Counts only currently connected and enabled keyboards (`present && Enabled`).
   - If disabling a keyboard would leave `0` active keyboards, the confirmation modal escalates to a red **Last Active Keyboard** warning, offers a direct **Open On-Screen Keyboard (`osk.exe`)** button, and keeps the **Disable** button locked until you type `DISABLE`.
   - Re-enumerates keyboards immediately before applying a disable action (TOCTOU guard) so unplugging a fallback USB keyboard while the modal is open upgrades the guard instead of silently proceeding.
2. **15-Second Auto-Revert Countdown**
   - When `pnputil /disable-device` applies immediately (exit code `0`), KeyGuard starts a **15-second auto-revert countdown** banner and locks additional disable or restart actions until resolved.
   - If you disabled the wrong keyboard and can no longer type or click **Keep Disabled**, hands-off automatically re-enables the keyboard when the timer reaches `0`.
   - When `pnputil` returns exit code `3010` (restart required to stop the driver), KeyGuard skips the countdown and displays a **Pending Restart** banner with **Undo (Enable Back)** and a confirmed **Restart Windows** action.
3. **Close-Guard Protection**
   - Window close requests are intercepted (`exit_on_close_request(false)`).
   - If you click the window close button (`X`) while an auto-revert countdown is active, KeyGuard immediately re-enables the keyboard before closing. If that revert attempt fails, KeyGuard blocks window closure and shows a high-contrast error alert with **Retry Re-Enable** and **OSK**.
4. **Privacy-Safe Raw Input (`RID_HEADER` Only)**
   - Registers keyboard Raw Input with `dwFlags = 0` (**never** `RIDEV_INPUTSINK`), so `WM_INPUT` messages are received **only while KeyGuard's own window has foreground focus**.
   - Queries **strictly `GetRawInputData(..., RID_HEADER, ...)`** to resolve the source `hDevice` PnP instance ID. `RID_INPUT` and `RAWKEYBOARD` are never requested—no keystrokes, scan codes, virtual keys, or characters are ever read, logged, or stored.
5. **Windows 10 vs. Windows 11 22H2+ `/force` Behavior**
   - On startup, KeyGuard checks both the Windows build number and `pnputil /?` output to determine whether `/force` is supported.
   - **Windows 11 22H2+ (Build 22621+ / `/force` supported):** Critical internal PS/2 or ACPI keyboards require explicit `/force` acknowledgment in the modal, after which KeyGuard runs `pnputil /disable-device "<InstanceId>" /force` without any console popup (`CREATE_NO_WINDOW`).
   - **Windows 10 / Older Builds (No `/force`):** KeyGuard runs `pnputil /disable-device "<InstanceId>"` without `/force`. If Windows refuses to disable a critical internal keyboard, KeyGuard detects the failure cleanly and explains that Windows 11 22H2+ `/force` support is required—without triggering a false countdown.
6. **Atomic Local Persistence**
   - Aliases, theme/language preferences, managed disabled IDs, and bounded action history (last 200 entries) are stored atomically in `%LOCALAPPDATA%\KeyGuard\state.json` (write `.tmp` + rename). Corrupt files are backed up automatically (`state.json.corrupt.bak`) and recovered cleanly.

### Download (Prebuilt Windows x64 Binary)

Download the latest standalone Windows x64 executable directly from **[GitHub Releases](https://github.com/FaYeest/keyguard/releases/latest)** (built automatically via GitHub Actions with static CRT `+crt-static`—no Visual C++ Redistributable required):

- **`keyguard.exe`** — standalone portable executable (double-click to run; prompts once for Administrator UAC).
- **`keyguard-v<version>-windows-x64.zip`** — portable archive containing `keyguard.exe` and `README.md`.
- **`SHA256SUMS.txt`** — verify download integrity in PowerShell:
  ```powershell
  Get-FileHash .\keyguard.exe -Algorithm SHA256
  ```

> **Automated CI/CD:** Every branch push and pull request runs automated unit tests, `-D warnings` checks, release builds, and read-only PE manifest/icon/CRT verification. Merges to `main` automatically publish a stable `v<version>` release whenever `Cargo.toml`'s version is new, or update the rolling `nightly` pre-release otherwise.

### Building & Testing Safely from Source

**Prerequisites:** Windows 10/11 (`x86_64`) and a stable Rust toolchain (`rustc` + `cargo`).

```powershell
# Run the full automated unit-test suite (safe: all destructive OS actions are mocked;
# no UAC elevation required and no keyboards are disabled or modified)
cargo test

# Verify zero warnings on both library and binary targets
cargo rustc --lib -- -D warnings
cargo rustc --bin keyguard -- -D warnings

# Build the optimized release executable (target\release\keyguard.exe)
cargo build --release
```

The release binary is produced at `target\release\keyguard.exe` with embedded `requireAdministrator` UAC manifest, `PerMonitorV2` DPI awareness, and multi-resolution icon resources.

### Manual End-to-End Verification Checklist (Real Laptop)

*Automated tests intentionally mock all destructive operations. After `cargo build --release`, verify on a real laptop with an external USB keyboard connected:*

1. Double-clicking `target\release\keyguard.exe` triggers a single UAC Admin prompt, displays the custom KeyGuard icon in the taskbar and titlebar, and opens with zero flashing CMD/PowerShell console windows.
2. Only connected keyboards appear by default (e.g., 2 active out of 16 total); toggling **Show disconnected devices** reveals phantom/disconnected entries.
3. Pressing any key on the external USB keyboard or internal PS/2 keyboard highlights the corresponding card immediately while KeyGuard is focused (and does nothing while KeyGuard is unfocused).
4. Setting a Custom Alias persists across app restarts (`%LOCALAPPDATA%\KeyGuard\state.json`).
5. Unplugging and re-plugging an external USB keyboard refreshes the list automatically within ~0.5s.
6. Clicking **Disable** on a keyboard opens the adaptive modal; if exit code is `0`, the 15-second auto-revert countdown banner appears and auto-reverts if ignored or if the window close button (`X`) is clicked; if exit code is `3010`, the **Pending Restart** badge and **Undo (Enable Back)** / **Restart Windows** buttons appear instead.
7. Clicking **OSK**, **Copy Diagnostics**, **Theme toggle**, **EN/ID toggle**, **1-Click Restore All**, and **Export JSON / TXT** all work as expected.

---

## KeyGuard — Pengelola Keyboard Laptop (Bahasa Indonesia)

### Ringkasan

**KeyGuard** (`keyguard.exe`) adalah aplikasi desktop Windows natif yang ditulis menggunakan Rust (`iced` + Win32 API) untuk mengidentifikasi, menonaktifkan sementara, dan memulihkan keyboard internal maupun eksternal laptop secara aman—tanpa risiko terkunci dari Windows.

Saat keyboard bawaan laptop rusak (tombol menempel atau mengetik sendiri), pengguna biasanya menghubungkan keyboard USB/Bluetooth eksternal lalu perlu menonaktifkan keyboard internal. Melakukannya lewat Device Manager atau skrip manual rawan salah pilih karena Windows sering menampilkan banyak entri `HID Keyboard Device` generik, mencampur perangkat terputus (*phantom*), serta pada Windows 11 22H2+ mewajibkan opsi `pnputil /disable-device ... /force` untuk perangkat input kritis.

### Peningkatan Dibanding `legacy/Keyboard-Internal-Manager-v2.bat`

Skrip lama (diarsipkan di [`legacy/Keyboard-Internal-Manager-v2.bat`](legacy/Keyboard-Internal-Manager-v2.bat)) mendekode skrip PowerShell Base64 ke folder `%TEMP%` dan menjalankan `Invoke-Expression` di jendela konsol. KeyGuard menggantikannya secara menyeluruh:

- **Satu Executable Natif Tanpa Konsol Berkedip:** Dikompilasi sebagai aplikasi GUI Windows natif (`windows_subsystem = "windows"`) dengan ikon khusus, manifest UAC `requireAdministrator`, dan dukungan DPI `PerMonitorV2`—tanpa file sementara `.b64` dan tanpa jendela CMD/PowerShell.
- **Enumerasi Win32 SetupAPI Natif & Nama Produk USB Induk:** Menyembunyikan perangkat terputus (*phantom*) secara default (dengan tombol tampilkan/sembunyikan) dan menelusuri node induk USB agar perangkat generik tampil dengan nama aslinya (misalnya `Keychron K2 Pro`), dilengkapi fitur **Alias Kustom** persisten.
- **Identifikasi Langsung Tekan Tombol (`RID_HEADER`):** Tekan tombol apa saja saat jendela KeyGuard aktif untuk langsung menyorot kartu keyboard fisik yang bersangkutan.
- **Deteksi Hotplug Otomatis:** Mencolokkan atau mencabut keyboard USB/Bluetooth otomatis memperbarui daftar perangkat melalui `CM_Register_Notification`.
- **Perlindungan Anti-Terkunci Berlapis:** Penghitung keyboard aktif, modal konfirmasi adaptif (peringatan merah + tombol **OSK** + ketik `DISABLE` untuk keyboard aktif terakhir), **hitung mundur 15 detik pengembalian otomatis**, **penjaga tutup jendela (`close-guard`)**, penanganan khusus **exit code `3010` (Pending Restart + Undo)**, **Pemulihan 1-Klik (Restore All)**, serta **Ekspor JSON / TXT**.
- **Dwibahasa & Tema Adaptif:** Mendukung **Bahasa Indonesia / English** dan tema **Sistem / Terang / Gelap** berkontras tinggi (WCAG AA) dengan penyimpanan otomatis.

### Jaminan Keamanan & Privasi

1. **Perlindungan Anti-Terkunci & Keyboard Aktif Terakhir:** Menghitung hanya keyboard yang benar-benar terhubung dan aktif (`present && Enabled`). Jika penonaktifan akan menyisakan `0` keyboard aktif, modal menampilkan peringatan merah, tombol cepat buka **Keyboard Layar (`osk.exe`)**, dan mengunci tombol **Nonaktifkan** sampai pengguna mengetik `DISABLE`. Sebelum mengeksekusi penonaktifan, KeyGuard selalu mengenumerasi ulang perangkat secara langsung (pencegahan TOCTOU) agar pencabutan keyboard cadangan saat modal terbuka tidak pernah lolos.
2. **Hitung Mundur Pengembalian Otomatis 15 Detik:** Jika `pnputil` langsung menonaktifkan perangkat (exit code `0`), KeyGuard menjalankan hitung mundur 15 detik dan mengunci aksi penonaktifan/restart lain. Jika salah menonaktifkan keyboard, cukup diamkan 15 detik dan KeyGuard otomatis mengaktifkannya kembali. Jika `pnputil` mengembalikan exit code `3010` (memerlukan restart), hitung mundur dilewati dan muncul banner **Menunggu Restart** lengkap dengan tombol **Batalkan (Aktifkan Kembali)** dan **Restart Windows** terkonfirmasi.
3. **Penjaga Tutup Jendela (`Close-Guard`):** Jika tombol tutup jendela (`X`) diklik saat hitung mundur 15 detik masih berjalan, KeyGuard langsung mengaktifkan kembali keyboard sebelum menutup aplikasi. Apabila pemulihan gagal, penutupan jendela ditahan dan ditampilkan peringatan merah dengan tombol **Coba Aktifkan Lagi** serta **OSK**.
4. **Raw Input Ramah Privasi (`RID_HEADER` Saja):** Mendaftarkan Raw Input dengan `dwFlags = 0` (**tidak pernah** `RIDEV_INPUTSINK`) sehingga hanya aktif saat jendela KeyGuard sedang fokus, dan hanya membaca header perangkat (`GetRawInputData(..., RID_HEADER, ...)`) untuk memperoleh ID perangkat—**tidak pernah** membaca `RID_INPUT` / `RAWKEYBOARD`, tombol yang ditekan, scan code, maupun karakter.
5. **Kompatibilitas `/force` Windows 10 vs. Windows 11 22H2+:** KeyGuard mendeteksi dukungan `/force` dari versi Windows dan `pnputil /?`. Pada Windows 11 22H2+, keyboard internal kritis memerlukan centang konfirmasi `/force` sebelum menjalankan `pnputil /disable-device "<InstanceId>" /force` secara tersembunyi (`CREATE_NO_WINDOW`). Pada Windows 10 tanpa `/force`, KeyGuard menjalankan penonaktifan standar dan menampilkan pesan kompatibilitas yang jelas jika Windows menolaknya.
6. **Penyimpanan Lokal Atomik:** Preferensi tema/bahasa, alias kustom, ID perangkat yang dinonaktifkan, dan histori aksi (maks. 200 entri) disimpan secara atomik ke `%LOCALAPPDATA%\KeyGuard\state.json`. File yang rusak dicadangkan otomatis (`state.json.corrupt.bak`) dan dipulihkan ke bawaan.

### Unduh (Executable Windows x64 Siap Pakai)

Unduh langsung file executable siap pakai dari halaman **[GitHub Releases](https://github.com/FaYeest/keyguard/releases/latest)** (dibangun otomatis oleh GitHub Actions dengan static CRT `+crt-static`—tidak perlu menginstal Visual C++ Redistributable):

- **`keyguard.exe`** — satu file executable portabel (klik ganda untuk menjalankan; akan meminta izin UAC Administrator sekali).
- **`keyguard-v<version>-windows-x64.zip`** — arsip portabel berisi `keyguard.exe` dan `README.md`.
- **`SHA256SUMS.txt`** — verifikasi integritas file di PowerShell:
  ```powershell
  Get-FileHash .\keyguard.exe -Algorithm SHA256
  ```

> **CI/CD Otomatis:** Setiap push branch dan Pull Request otomatis menjalankan unit test, pemeriksaan `-D warnings`, build rilis, dan audit PE read-only (manifest UAC/DPI, ikon, static CRT). Setiap merge ke `main` otomatis menerbitkan rilis stabil `v<version>` saat versi di `Cargo.toml` baru, atau memperbarui pre-release `nightly` jika versi belum dinaikkan.

### Cara Build & Pengujian Aman dari Kode Sumber

**Prasyarat:** Windows 10/11 (`x86_64`) dan toolchain Rust stabil (`rustc` + `cargo`).

```powershell
# Menjalankan seluruh unit test otomatis (aman: semua aksi OS destruktif menggunakan mock;
# tidak memerlukan hak Administrator dan tidak mengubah status keyboard apa pun)
cargo test

# Memverifikasi nol peringatan kompilasi pada pustaka maupun biner
cargo rustc --lib -- -D warnings
cargo rustc --bin keyguard -- -D warnings

# Membangun executable rilis yang dioptimalkan (target\release\keyguard.exe)
cargo build --release
```

### Daftar Periksa Verifikasi Manual End-to-End (Laptop Nyata)

*Pengujian otomatis sengaja menggunakan mock untuk seluruh aksi destruktif. Setelah menjalankan `cargo build --release`, uji langsung pada laptop nyata dengan keyboard USB eksternal terpasang:*

1. Klik ganda `target\release\keyguard.exe` memunculkan satu prompt UAC Administrator, menampilkan ikon KeyGuard di taskbar & titlebar, dan terbuka tanpa jendela konsol CMD/PowerShell yang berkedip.
2. Secara bawaan hanya keyboard yang terhubung yang tampil (misalnya 2 aktif dari 16 total); mengaktifkan tombol **Tampilkan perangkat terputus** akan memperlihatkan perangkat terputus (*phantom*).
3. Menekan tombol apa saja pada keyboard USB eksternal atau keyboard internal PS/2 langsung menyorot kartu yang sesuai saat KeyGuard fokus (dan tidak bereaksi saat KeyGuard tidak fokus).
4. Menetapkan **Alias Kustom** tetap tersimpan setelah aplikasi ditutup dan dibuka kembali (`%LOCALAPPDATA%\KeyGuard\state.json`).
5. Mencabut dan memasang kembali keyboard USB eksternal memperbarui daftar perangkat secara otomatis dalam ~0,5 detik.
6. Mengklik **Nonaktifkan** membuka modal adaptif; jika exit code `0`, banner hitung mundur 15 detik muncul dan otomatis memulihkan keyboard jika dibiarkan atau jika tombol tutup (`X`) diklik; jika exit code `3010`, lencana **Menunggu Restart** serta tombol **Batalkan (Aktifkan Kembali)** / **Restart Windows** yang muncul.
7. Tombol **OSK**, **Salin Diagnostik**, **Tema**, **Bahasa (EN/ID)**, **Pulihkan Semua (1-Klik)**, dan **Ekspor JSON / TXT** seluruhnya berfungsi sesuai spesifikasi.
