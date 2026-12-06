# KeyGuard — Technical & Product Specification

**Date:** 2026-12-06  
**Project Directory:** `D:\Project\Keyboard-Drivers-Disabler`  
**Binary / App Name:** `KeyGuard` (`keyguard.exe`)  
**Replaces:** `Keyboard-Internal-Manager-v2.bat` (archived to `legacy/Keyboard-Internal-Manager-v2.bat`)

---

## 1. Overview & Goals

KeyGuard is a standalone, native Windows desktop utility written in Pure Rust for safely inspecting, identifying, disabling, and restoring laptop internal (and external) keyboards without PowerShell scripts, temporary Base64 files, or antivirus-triggering workarounds.

### Primary Goals
- **Public-Release Ready (Windows 10 & 11):** Dynamically detect OS capabilities (including `pnputil /force` availability on Windows 11 22H2+), prioritizing Windows 11 UX while degrading gracefully on Windows 10.
- **Single Portable Native Binary:** Pure Rust GUI (`iced 0.14.0` with `tiny-skia` CPU renderer) compiled with `x86_64-pc-windows-gnu`, zero WebView2 dependency, works even in Safe Mode or without updated GPU drivers.
- **Anti-Lockout First:** Prevent users from accidentally locking themselves out of Windows through active-keyboard counting, adaptive confirmation friction, quick On-Screen Keyboard (`osk.exe`) access, a 15-second auto-revert countdown for instant disables, close-request revert protection, and 1-Click Restore.
- **Zero-Guesswork Device Identification:** Filter out disconnected phantom (`CM_PROB_PHANTOM`) devices by default, resolve parent USB product names via Win32, support user-defined custom aliases, and highlight whichever physical keyboard is pressed via privacy-safe window-focused Raw Input (`RID_HEADER` only).

### Explicit Non-Goals (v1)
- No kernel filter drivers (`i8042prt` registry edits or custom `.sys` drivers).
- No background system-tray daemon or automatic USB plug/unplug auto-disable.
- No global keyboard hooks (`WH_KEYBOARD_LL`) or background input sinks (`RIDEV_INPUTSINK`); KeyGuard never reads or logs keystroke characters.

---

## 2. Environment, Toolchain & Packaging Constraints

- **Target Triple:** `x86_64-pc-windows-gnu` (tested with `rustc 1.100.1`, `cargo 1.100.1`, `w64devkit` `gcc.exe` + `windres.exe`).
- **GUI Framework:** `iced = "0.14.0"` with `default-features = false, features = ["tiny-skia", "crisp", "tokio"]`.
- **Win32 Bindings:** `windows-sys = "0.61"` (minimal required feature flags only).
- **Other Dependencies:** `serde = "1"` (derive), `serde_json = "1"`, `chrono = "0.4"`, `rfd = "0.18"` (native Windows Save File dialog for log export), `tauri-winres = "0.3"` (build dependency for embedding icon & UAC manifest with `windres`).
- **Windows Manifest (`assets/keyguard.manifest`):**
  - `requestedExecutionLevel level="requireAdministrator" uiAccess="false"` (elevate once at startup so toggle, auto-revert, and emergency restore never stall behind extra UAC prompts).
  - Per-Monitor V2 DPI awareness (`PerMonitorV2`).
  - Windows Common Controls v6 dependency (modern native dialogs).
- **Application Icon:** Custom `assets/keyguard.ico` embedded into `keyguard.exe` via `build.rs` and loaded into the `iced` window icon via RGBA bytes (`iced::window::icon::from_rgba`).
- **Release Profile:** `opt-level = 3`, `lto = true`, `codegen-units = 1`, `strip = true`, `panic = "abort"`.
- **Repository Hygiene:** Initialize Git (`git init`), add Rust `.gitignore`, move `Keyboard-Internal-Manager-v2.bat` to `legacy/Keyboard-Internal-Manager-v2.bat`, and include bilingual `README.md` (EN/ID).

---

## 3. Architecture & Subsystems

### 3.1 Native Win32 Enumeration (`SetupAPI` + `CfgMgr32`)
- Enumerate all devices in `GUID_DEVCLASS_KEYBOARD` **without** `DIGCF_PRESENT`, so both active/disabled present devices and unplugged phantom devices are visible when requested.
- For each device, read:
  - `InstanceId` (`SetupDiGetDeviceInstanceIdW`)
  - `Present` & `ProblemCode` (`CM_Get_DevNode_Status`):
    - `Enabled`: `present == true && problem_code == 0`
    - `Disabled`: `present == true && problem_code == CM_PROB_DISABLED (22)`
    - `Problem(u32)`: `present == true && problem_code != 0 && problem_code != 22`
    - `Disconnected`: `present == false || problem_code == CM_PROB_PHANTOM (45)`
  - `FriendlyName` (`DEVPKEY_Device_FriendlyName` / `SPDRP_FRIENDLYNAME` fallback `SPDRP_DEVICEDESC`)
  - `Manufacturer` (`SPDRP_MFG`)
  - `Enumerator` (`SPDRP_ENUMERATOR_NAME`, e.g. `ACPI`, `HID`, `USB`, `BTHENUM`)
  - `HardwareIds` (`SPDRP_HARDWAREID`)
  - `RemovalPolicy` (`DEVPKEY_Device_RemovalPolicy`)
  - `BusReportedName` (`DEVPKEY_Device_BusReportedDeviceDesc`)
- **Parent USB Product Name Resolution:**
  - When a device has a generic name (e.g., `"HID Keyboard Device"`) or lives under `HID\`, walk up up to 3 parent devnodes (`CM_Get_Parent`) checking `DEVPKEY_Device_BusReportedDeviceDesc` and non-generic `FriendlyName` / `DeviceDesc` (skipping generic USB hubs/composite names like `"USB Input Device"` or `"USB Composite Device"`). Store any resolved product name in `parent_product_name`.
- **Origin Classification (`DeviceOrigin`):**
  - `InternalPs2`: `InstanceId` starts with `ACPI\` or `PS/2\` (case-insensitive) or `Enumerator` is `ACPI`. Marked `is_critical_input = true`.
  - `ExternalUsb`: `Enumerator` is `USB` or `RemovalPolicy` indicates removable (`CM_REMOVAL_POLICY_EXPECT_SURPRISE_REMOVAL (3)` or `CM_REMOVAL_POLICY_EXPECT_ORDERLY_REMOVAL (2)`), or parent enumerator is `USB` with removable policy.
  - `ExternalBluetooth`: `Enumerator` is `BTHENUM` or `BTHLEDEVICE` or `InstanceId` starts with `BTHENUM\` / `BTHLEDEVICE\`.
  - `HidAmbiguous`: `HID\` device that is neither clearly PS/2/ACPI nor clearly removable USB/Bluetooth (could be internal I2C/USB laptop keyboard or external HID dongle; user can verify with Raw Input Identify).
- **Display Name Priority:**
  1. User Custom Alias (trimmed, non-empty)
  2. Resolved `parent_product_name` (if present and distinct from generic name)
  3. `friendly_name`
  4. Fallback `"(Unnamed Keyboard)"` / `"(Nama tidak tersedia)"`

### 3.2 PnPUtil Action Executor
- Execute `%SystemRoot%\System32\pnputil.exe` directly via `std::process::Command` with Windows creation flag `CREATE_NO_WINDOW (0x0800_0000)` — never via `cmd.exe`, never via `powershell.exe`.
- **Startup Capability Detection (`OsCapabilities`):**
  - Read OS major/minor/build version (via Win32 `RtlGetVersion` or `GetVersionExW` / registry `CurrentBuildNumber`).
  - Run `pnputil.exe /?` (hidden) once at startup and check case-insensitively for `/force` (boundary-matched so it works across all Windows UI languages).
- **Disable Execution Policy:**
  - If `device.is_critical_input` (`ACPI\` / `PS/2\`) AND `capabilities.supports_pnputil_force`: run `pnputil /disable-device <instance_id> /force`.
  - If `device.is_critical_input` AND `!capabilities.supports_pnputil_force` (Windows 10 / Win 11 < 22H2): **attempt `pnputil /disable-device <instance_id>` without `/force` first**. If exit code is non-zero, classify outcome as `NeedsWin11Force` and display an explanatory compatibility banner noting Windows 11 22H2+ is required for `/force`.
  - For non-critical devices (`USB\`, `HID\`, `BTHENUM\`): run `pnputil /disable-device <instance_id>`.
- **Enable Execution Policy:**
  - Always run `pnputil /enable-device <instance_id>`.
- **Exit Code Classification (language-independent — never parses localized stdout text):**
  - `0` (`ERROR_SUCCESS`) → `ActionOutcome::Applied`
  - `3010` (`ERROR_SUCCESS_REBOOT_REQUIRED`) → `ActionOutcome::RebootRequired`
  - Other non-zero → `ActionOutcome::NeedsWin11Force` (only when critical + no `/force`) or `ActionOutcome::Failed { exit_code, output }`
- **System Helpers:**
  - `launch_osk()`: launches `%SystemRoot%\System32\osk.exe` via `ShellExecuteW` / `Command`.
  - `trigger_windows_restart()`: runs `shutdown.exe /r /t 0` (only callable after an explicit user confirmation modal).

### 3.3 Real-Time Hotplug Watcher
- Register a Win32 `CM_Register_Notification` callback filtered to `CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE` with `GUID_DEVINTERFACE_KEYBOARD` (`{884B96C3-56EF-11D1-BC8C-00A0C91405DD}`).
- Debounce rapid arrival/removal bursts (~250ms) and emit `Message::DevicesChanged` through an `iced::Subscription` channel to automatically refresh the device list.

### 3.4 Privacy-Safe Raw Input Identify (Window-Focused Only)
- On window startup, retrieve KeyGuard's own Win32 `HWND` via `iced::window::run` (`raw_window_handle::Win32WindowHandle`) and attach a `SetWindowSubclass` handler.
- Call `RegisterRawInputDevices` with `usUsagePage = 0x01` (Generic Desktop), `usUsage = 0x06` (Keyboard), **`dwFlags = 0` (NO `RIDEV_INPUTSINK`)**, `hwndTarget = keyguard_hwnd`.
  - Because `RIDEV_INPUTSINK` is **not** set, Windows only delivers `WM_INPUT` while KeyGuard has foreground focus.
- On `WM_INPUT`:
  - Call `GetRawInputData(hrawinput, RID_HEADER, ...)` — reads **only** `RAWINPUTHEADER.hDevice`; **never** reads `RAWKEYBOARD` scan codes, virtual keys, or characters.
  - Call `GetRawInputDeviceInfoW(header.hDevice, RIDI_DEVICENAME, ...)` to get the device interface path (e.g., `\\?\ACPI#MSI0007#4&2c29d78a&0#{884b96c3-...}`).
  - Normalize the path to PnP `InstanceId` (`ACPI\MSI0007\4&2C29D78A&0`), emit `Message::RawInputIdentified(instance_id)` to highlight/pulse the matching device card for **2 seconds**.
  - Always forward to `DefSubclassProc` so normal `iced` typing/navigation works untouched.

---

## 4. Safety & Anti-Lockout Flow

### 4.1 Active Keyboard Counting
- `active_keyboard_count` counts **only** devices where `status == DeviceStatus::Enabled` (`present == true && problem_code == 0`). Disconnected phantom devices and already-disabled devices are **never** counted as usable fallback keyboards.

### 4.2 Adaptive Disable Confirmation
- **Normal Risk (`active_keyboard_count > 1`):**
  - Open confirmation modal showing target keyboard name, Instance ID, and count of remaining active keyboards.
  - If `is_critical_input && supports_pnputil_force`: require checking an explicit *"I understand `/force` bypasses Windows critical-input protection"* checkbox before the **Disable** button enables.
- **High Risk (`active_keyboard_count <= 1` — Last Active Keyboard):**
  - Open elevated lockout-warning modal with red warning banner.
  - Provide a direct **"Open On-Screen Keyboard (OSK)"** button right inside the modal.
  - Require typing **`DISABLE`** (case-insensitive trimmed or exact `DISABLE` — exact `DISABLE` for deliberate friction) AND checking the `/force` acknowledgment (if applicable) before **Disable** enables.
- Only one disable/enable operation or revert countdown may run at a time; concurrent disable actions are blocked while a countdown is active.

### 4.3 Post-Disable Behavior: Exit `0` vs Exit `3010`
- **Exit `0` (`Applied` — Instant Disable):**
  - Record device in `managed_disabled_ids` and append to history.
  - Start a **15-second auto-revert countdown** banner at the top of the window:
    - Shows remaining seconds (`15s` → `0s`), keyboard name, **"Keep Disabled"** (`Pertahankan`) button, and **"Revert Now"** (`Batalkan Sekarang`) button.
    - Clicking **Keep Disabled** cancels the timer and finalizes the disable.
    - Clicking **Revert Now** or letting the timer hit `0` immediately executes `pnputil /enable-device <id>` and logs the auto-revert.
  - **Window Close Guard (`exit_on_close_request(false)`):**
    - If the user attempts to close KeyGuard while a 15-second countdown is active, KeyGuard intercepts the close request and **automatically re-enables** that keyboard first.
    - If re-enable succeeds (`Applied` or `RebootRequired`), KeyGuard closes cleanly.
    - If re-enable **fails**, KeyGuard cancels closing and shows a persistent red recovery alert with a Retry button so the user is not silently locked out.
- **Exit `3010` (`RebootRequired` — Pending Restart):**
  - **Skip** the 15-second countdown (the keyboard has not stopped yet).
  - Mark the device card with a **`Pending Restart`** badge.
  - Show a persistent info banner with:
    - **"Undo (Enable Back)"** button (calls `pnputil /enable-device <id>`).
    - **"Restart Windows"** button (opens a separate explicit confirmation dialog before calling `shutdown.exe /r /t 0`).

### 4.4 1-Click Restore & Persistence
- **Storage Path:** `%LOCALAPPDATA%\KeyGuard\state.json`.
- **Atomic Writes:** Write to `%LOCALAPPDATA%\KeyGuard\state.json.tmp`, flush, and atomically replace `state.json`.
- **Corrupt File Resilience:** If `state.json` fails to parse, rename it to `state.json.corrupt.bak`, surface a non-blocking warning toast, and initialize clean defaults.
- **Persisted Fields:**
  - `schema_version: u32` (`1`)
  - `language: LocalePref` (`Auto` | `En` | `Id`)
  - `theme: ThemePref` (`System` | `Light` | `Dark`)
  - `aliases: BTreeMap<String, String>` (normalized uppercase `InstanceId` → custom alias)
  - `managed_disabled_ids: BTreeSet<String>` (normalized uppercase `InstanceId`s disabled by KeyGuard)
  - `history: Vec<HistoryEntry>` (capped to latest 200 entries; timestamp RFC3339, action, instance_id, display_name, outcome, exit_code, details)
- **1-Click Restore Scope:**
  - Lists **all** currently `Disabled` keyboards in Windows (even those disabled via legacy `.bat` or Device Manager), tagging each with **"Disabled by KeyGuard"** vs **"Disabled externally"**.
  - Clicking **"Restore All Disabled Keyboards"** enables every disabled keyboard sequentially, updates `managed_disabled_ids`, logs each result, and refreshes the device list.
- **Export Log:**
  - Export history + current device snapshot to `.json` or `.txt` via native Windows Save dialog (`rfd::FileDialog`).

---

## 5. UI Layout, Theme & Localization

### 5.1 Compact Header + Tabs Layout
- Default window size: `780 x 620`, minimum size `660 x 500`, centered on launch.
- **Header Bar:**
  - App title (`KeyGuard`) + compact OS capability pill (e.g. `Win 11 • /force OK` or `Win 10 • No /force`).
  - Quick action buttons: **OSK**, **Refresh**, **Theme** (`System` / `Light` / `Dark`), **Language** (`EN` / `ID`).
- **Global Banner Slot (between header and tabs, shown only when relevant):**
  - 15-second Auto-Revert Countdown banner (prominent warning accent, Keep / Revert buttons).
  - Pending Restart banner (Undo / Restart Windows buttons).
  - Compatibility / Error / Success toast banner (dismissible).
- **Tab Bar:**
  - **Tab 1 — Devices (`Perangkat`):**
    - Top bar: Active keyboard counter, Raw Input hint pill (*"Press any key to highlight keyboard"* / *"Tekan tombol apa saja untuk sorot keyboard"*), and toggle *"Show disconnected devices (N)"* (default **OFF**).
    - Scrollable list of **Keyboard Cards**:
      - Left/Top: Display Name (Alias or Parent USB Name or Friendly Name), status pill (`Active` / `Disabled` / `Pending Restart` / `Disconnected`), origin badge (`Internal PS/2` / `External USB` / `Bluetooth` / `HID`), and live green/blue **Pulse Badge (`Key Pressed!`)** when triggered by Raw Input.
      - Right: Primary action button (**Disable** / **Enable**), **Rename Alias** button, and **Details** expand toggle.
      - Expandable Diagnostic Drawer: Instance ID, Manufacturer, Bus/Enumerator, Parent Product Name, Problem Code, Hardware IDs, plus **"Copy Diagnostics"** button (copies formatted block to clipboard via `iced::clipboard::write`).
  - **Tab 2 — History & Restore (`Histori & Restore`):**
    - Top section: **Disabled Keyboards Recovery Panel** listing all currently disabled keyboards (tagged KeyGuard vs external) + prominent **"1-Click Restore All"** button.
    - Bottom section: **Action History Log** with timestamps, outcomes, and **"Export JSON"** / **"Export TXT"** buttons.

### 5.2 Bilingual EN & ID
- On first startup (`LocalePref::Auto`): query Windows user locale (`GetUserDefaultLocaleName`); if prefix is `"id"` (case-insensitive), select `Language::Id`, otherwise `Language::En`.
- Switching language in header saves explicit `LocalePref::En` or `LocalePref::Id` and updates all labels immediately.

### 5.3 Theme System
- On startup (`ThemePref::System`): read `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\AppsUseLightTheme` (`0` = Dark, `1` = Light; default Dark if unreadable).
- Header toggle cycles `System` → `Light` → `Dark` and persists preference.
- Clean custom `iced::Theme` palettes for both Light and Dark with strong WCAG AA text contrast and clear semantic colors (success green, warning amber, danger red, pulse cyan/blue).

---

## 6. Verification & Safety Policy

- **Automated Tests (`cargo test`) MUST NEVER disable or enable real host hardware.** All state-machine, safety, storage, i18n, pnputil argument/exit-code, and Raw Input path tests run strictly against pure functions and a `MockBackend`.
- **Read-Only Live Test:** `setupapi::enumerate_keyboards()` may be verified in a read-only test confirming enumeration succeeds on Windows without altering any device state.
- **Release Build Check:** `cargo build --release` on `x86_64-pc-windows-gnu` produces `target\release\keyguard.exe` with embedded icon and `requireAdministrator` manifest.
