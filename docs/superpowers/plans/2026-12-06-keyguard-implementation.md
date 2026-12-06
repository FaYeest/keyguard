# KeyGuard Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build **KeyGuard** (`keyguard.exe`), a standalone Pure Rust (`iced 0.14.0` + `tiny-skia`) Windows desktop utility replacing `Keyboard-Internal-Manager-v2.bat` with native Win32 keyboard enumeration, privacy-safe Raw Input identification, adaptive anti-lockout safety (15-second auto-revert & close-guard), pending-restart handling, 1-Click Restore, bilingual EN/ID UI, and System/Light/Dark theming.

**Architecture:** Clean Elm/TEA architecture (`iced 0.14.0`) split into a pure, mock-tested domain & state-machine core (`model`, `i18n`, `storage`, `state`) and an isolated Windows platform layer (`backend::setupapi`, `backend::pnputil`, `backend::hotplug`, `backend::raw_input`, `theme`). All destructive Win32/PnPUtil calls sit behind the `KeyboardBackend` trait so every safety rule is verified with `cargo test` without ever touching the developer's real keyboard.

**Tech Stack:** Rust (`x86_64-pc-windows-gnu`, `rustc 1.100.1`, `w64devkit` + `windres.exe`), `iced 0.14.0` (`tiny-skia`, `crisp`, `tokio`), `windows-sys 0.61`, `serde` + `serde_json`, `chrono`, `rfd 0.18`, `tauri-winres 0.3`.

**Spec:** `docs/superpowers/specs/2026-12-06-keyguard-design.md`

## Global Constraints

- Binary name: `keyguard` (`keyguard.exe`), window title: `KeyGuard`, AppData directory: `%LOCALAPPDATA%\KeyGuard\state.json`.
- Target toolchain: `x86_64-pc-windows-gnu` with `w64devkit` (`gcc.exe`, `windres.exe`).
- GUI dependency: `iced = { version = "0.14.0", default-features = false, features = ["tiny-skia", "crisp", "tokio"] }` (NO `wgpu`, NO WebView2).
- UAC manifest embedded via `build.rs`: `requestedExecutionLevel level="requireAdministrator" uiAccess="false"`, `PerMonitorV2` DPI awareness, Common Controls v6.
- Release profile: `opt-level = 3`, `lto = true`, `codegen-units = 1`, `strip = true`, `panic = "abort"`.
- Zero `powershell.exe`, zero `cmd.exe`, zero temporary `.b64`/script files; invoke `%SystemRoot%\System32\pnputil.exe` directly with `CREATE_NO_WINDOW (0x0800_0000)`.
- Raw Input Identify MUST NOT use `RIDEV_INPUTSINK` (`dwFlags = 0` on KeyGuard's own HWND) and MUST ONLY call `GetRawInputData(..., RID_HEADER, ...)` (never reads `RAWKEYBOARD` key codes/characters).
- `cargo test` MUST NEVER execute real `pnputil /disable-device`, `pnputil /enable-device`, or `shutdown.exe` against the host machine.
- Legacy script `Keyboard-Internal-Manager-v2.bat` moved to `legacy/Keyboard-Internal-Manager-v2.bat`.

## Review Focus

1. **Corrupt or unreadable `%LOCALAPPDATA%\KeyGuard\state.json` (or missing parent folder):** Must back up the corrupt file to `state.json.corrupt.bak`, return default state with a warning flag, and never crash startup; saves must be atomic (`state.json.tmp` → rename). *(Pinned in Task 4: `test_load_corrupt_json_backs_up_and_returns_defaults`)*
2. **Case and delimiter mismatch between Win32 Raw Input `RIDI_DEVICENAME` (`\\?\ACPI#MSI0007#4&2c29d78a&0#{guid}`) and SetupAPI `InstanceId` (`ACPI\MSI0007\4&2C29D78A&0`), plus virtual/RDP/malformed paths:** Must normalize prefix/separators/GUID suffix and match ASCII case-insensitively while returning `None` safely for non-PnP or malformed paths. *(Pinned in Task 7: `test_normalize_raw_input_path_handles_case_guids_and_malformed_inputs`)*
3. **Window close (or concurrent disable attempt) while the 15-second auto-revert countdown is active:** Close request must intercept exit and re-enable the pending keyboard first; if re-enable fails, keep the window open with a red recovery error rather than locking the user out; starting a second disable during countdown must be ignored/blocked. *(Pinned in Task 8: `test_close_request_during_countdown_reverts_and_blocks_if_revert_fails`)*
4. **Active keyboard counting in the presence of disconnected phantom (`CM_PROB_PHANTOM`) or already-disabled keyboards:** Only `Present && Enabled` devices count toward `active_keyboard_count`; unplugging the only USB keyboard must immediately engage last-keyboard lockout protection (`DISABLE` confirmation + OSK offer) on the remaining PS/2 keyboard. *(Pinned in Task 2: `test_active_keyboard_count_excludes_phantom_and_disabled` & Task 8: `test_last_active_keyboard_requires_typed_disable_confirmation`)*
5. **Windows 10 / Win 11 < 22H2 without `pnputil /force` and non-English localized `pnputil` stdout:** Capability detection checks `/force` flag presence (case-insensitive) in `pnputil /?`, exit classification relies purely on numeric exit codes (`0`, `3010`, non-zero), and disabling an `ACPI\`/`PS/2\` device without `/force` tries normal disable first before returning `ActionOutcome::NeedsWin11Force` on failure. *(Pinned in Task 5: `test_non_force_os_critical_failure_maps_to_needs_win11_force_ignoring_localized_stdout`)*

---

## File Structure Map

| File | Responsibility |
| --- | --- |
| `Cargo.toml` | Package metadata (`keyguard`), pinned dependencies, optimized `[profile.release]` |
| `build.rs` | Embeds `assets/keyguard.ico` + `assets/keyguard.manifest` into Windows PE resources via `tauri-winres` |
| `assets/keyguard.manifest` | UAC `requireAdministrator`, PerMonitorV2 DPI, CommonControls v6 |
| `assets/keyguard.ico` & `src/icon.rs` | Custom KeyGuard vector-rendered icon (`.ico` for EXE + 32x32 RGBA for `iced` window icon) |
| `src/lib.rs` | Public module exports for unit & integration tests |
| `src/model.rs` | Core domain structs/enums, origin classification, display-name priority, active count |
| `src/i18n.rs` | Bilingual EN/ID catalog (`TextKey`), Windows locale detection (`GetUserDefaultLocaleName`) |
| `src/theme.rs` | Windows `AppsUseLightTheme` reader, custom KeyGuard Light & Dark `iced::Theme` palettes |
| `src/storage.rs` | Atomic `%LOCALAPPDATA%\KeyGuard\state.json` load/save, corrupt backup, JSON/TXT export |
| `src/backend/mod.rs` | `KeyboardBackend` trait + `Win32Backend` concrete implementation |
| `src/backend/pnputil.rs` | `/force` detection, hidden `pnputil.exe` runner, exit-code classifier, `osk.exe` & restart launchers |
| `src/backend/setupapi.rs` | Native `SetupAPI` + `CfgMgr32` keyboard enumeration & parent USB product-name resolution |
| `src/backend/hotplug.rs` | `CM_Register_Notification` watcher with 250ms debounce stream |
| `src/backend/raw_input.rs` | Focused-HWND `WM_INPUT` subclass (`RID_HEADER` only) & `RIDI_DEVICENAME` → `InstanceId` normalizer |
| `src/state.rs` | Elm/TEA `AppState`, `Message`, `update()` state machine (anti-lockout, 15s revert, close-guard, 1-Click Restore) |
| `src/ui/mod.rs` | Top-level `iced` layout (header, global banners, tab bar, modal overlay) |
| `src/ui/devices_view.rs` | Filter bar, Raw Input hint, keyboard cards, badges, alias editor, expandable diagnostics |
| `src/ui/history_view.rs` | Disabled-keyboard recovery panel (1-Click Restore) & action history timeline + export |
| `src/ui/modals.rs` | Adaptive disable confirmation modal, last-keyboard guard, pending-restart confirm modal |
| `src/main.rs` | `iced::application` wiring (`exit_on_close_request(false)`, icon, HWND subclass, subscriptions) |
| `legacy/Keyboard-Internal-Manager-v2.bat` | Archived legacy script |
| `README.md` | Bilingual EN/ID documentation, safety notes, build instructions |

---

### Task 1: Project Scaffold, Legacy Archive, Manifest & Icon Packaging

**Files:**
- Move: `Keyboard-Internal-Manager-v2.bat` → `legacy/Keyboard-Internal-Manager-v2.bat`
- Create: `.gitignore`
- Create: `Cargo.toml`
- Create: `assets/keyguard.manifest`
- Create: `assets/keyguard.ico`
- Create: `build.rs`
- Create: `src/icon.rs`
- Create: `src/lib.rs`
- Create: `src/main.rs` (minimal compiling placeholder)

**Interfaces:**
- Consumes: `w64devkit` (`gcc.exe`, `windres.exe`), `tauri-winres = "0.3"`, `iced = "0.14.0"`
- Produces:
  - `pub fn window_icon_rgba() -> (Vec<u8>, u32, u32)` in `src/icon.rs`
  - Compiled crate `keyguard` with `lib` and `bin` targets and embedded UAC manifest + `.ico`

- [ ] **Step 1: Initialize Git repository, `.gitignore`, and move legacy `.bat`**

Run:
```powershell
git init
New-Item -ItemType Directory -Path legacy, assets, src -Force | Out-Null
Move-Item -Path .\Keyboard-Internal-Manager-v2.bat -Destination .\legacy\Keyboard-Internal-Manager-v2.bat
```
Write `.gitignore` ignoring `/target`, `**/*.rs.bk`, `*.log`, `.DS_Store`, `Thumbs.db`.

- [ ] **Step 2: Create `assets/keyguard.manifest` and generate `assets/keyguard.ico` + `src/icon.rs`**

Write `assets/keyguard.manifest` declaring:
- `requestedExecutionLevel level="requireAdministrator" uiAccess="false"`
- `<dpiAwareness>PerMonitorV2</dpiAwareness>`
- `Microsoft.Windows.Common-Controls` v6.0.0.0 dependency

Implement `src/icon.rs` exposing `pub fn window_icon_rgba() -> (Vec<u8>, u32, u32)` that deterministically renders a crisp 32x32 RGBA shield+keyboard KeyGuard emblem (blue/teal shield with clean white keycap glyph), and generate matching multi-size (16x16, 32x32, 48x48, 256x256) `assets/keyguard.ico` (PNG-in-ICO or 32bpp BMP ICO) verified non-empty.

- [ ] **Step 3: Write `Cargo.toml`, `build.rs`, `src/lib.rs`, and minimal `src/main.rs`**

Pin dependencies in `Cargo.toml`:
- `iced = { version = "0.14.0", default-features = false, features = ["tiny-skia", "crisp", "tokio"] }`
- `windows-sys = { version = "0.61", features = ["Win32_Foundation", "Win32_Devices_DeviceAndDriverInstallation", "Win32_Devices_Properties", "Win32_Globalization", "Win32_Storage_FileSystem", "Win32_System_Registry", "Win32_System_Threading", "Win32_UI_Input", "Win32_UI_Input_KeyboardAndMouse", "Win32_UI_Shell", "Win32_UI_WindowsAndMessaging"] }`
- `serde = { version = "1", features = ["derive"] }`
- `serde_json = "1"`
- `chrono = { version = "0.4", features = ["serde"] }`
- `rfd = "0.18"`
- `[build-dependencies] tauri-winres = "0.3"`
- `[profile.release]` with `opt-level = 3`, `lto = true`, `codegen-units = 1`, `strip = true`, `panic = "abort"`.

In `build.rs`, configure `tauri_winres::WindowsResource::new()` on `cfg(target_os = "windows")` to embed `assets/keyguard.ico`, `assets/keyguard.manifest`, and `ProductName = "KeyGuard"` / `FileDescription = "KeyGuard — Laptop Keyboard Manager"`. Note: if `windres` is invoked via `tauri-winres`, verify it resolves `windres.exe` cleanly under `x86_64-pc-windows-gnu`.

- [ ] **Step 4: Write unit tests for icon dimensions and manifest XML contents**

Add tests in `src/icon.rs`:
```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_window_icon_rgba_has_expected_dimensions_and_non_empty_pixels() {
        let (bytes, w, h) = window_icon_rgba();
        assert_eq!((w, h), (32, 32));
        assert_eq!(bytes.len(), (w * h * 4) as usize);
        assert!(bytes.chunks_exact(4).any(|px| px[3] > 0));
    }

    #[test]
    fn test_embedded_manifest_requires_administrator() {
        let manifest = include_str!("../assets/keyguard.manifest");
        assert!(manifest.contains(r#"level="requireAdministrator""#));
        assert!(manifest.contains("PerMonitorV2"));
    }
}
```

- [ ] **Step 5: Run `cargo test` to verify scaffold, dependencies, and `windres` build succeed**

Run: `cargo test --lib icon`
Expected: PASS (2 tests passed, `build.rs` embeds `.ico` and `.manifest` without linker errors).

- [ ] **Step 6: Commit**

```bash
git add .gitignore Cargo.toml build.rs assets/ legacy/ src/
git commit -m "chore: scaffold KeyGuard Rust project with UAC manifest, icon, and legacy archive"
```

---

### Task 2: Core Domain Models & Device Classification (`src/model.rs`)

**Files:**
- Create: `src/model.rs`
- Modify: `src/lib.rs` (export `pub mod model;`)

**Interfaces:**
- Consumes: `serde`
- Produces (all `pub` in `keyguard::model`):
  - `pub enum DeviceStatus { Enabled, Disabled, Problem(u32), Disconnected }`
  - `pub enum DeviceOrigin { InternalPs2, ExternalUsb, ExternalBluetooth, HidAmbiguous }`
  - `pub struct KeyboardDevice { pub instance_id: String, pub friendly_name: String, pub parent_product_name: Option<String>, pub manufacturer: Option<String>, pub enumerator: Option<String>, pub hardware_ids: Vec<String>, pub status: DeviceStatus, pub problem_code: u32, pub present: bool, pub origin: DeviceOrigin, pub is_critical_input: bool }`
  - `pub struct OsCapabilities { pub major: u32, pub minor: u32, pub build: u32, pub supports_pnputil_force: bool }`
  - `pub enum ActionKind { Disable, Enable }`
  - `pub enum ActionOutcome { Applied, RebootRequired, NeedsWin11Force { exit_code: i32, output: String }, Failed { exit_code: i32, output: String } }`
  - `pub fn normalize_instance_id(id: &str) -> String`
  - `pub fn classify_origin(instance_id: &str, enumerator: Option<&str>, parent_enumerator: Option<&str>, removal_policy: Option<u32>) -> (DeviceOrigin, bool)`
  - `pub fn active_keyboard_count(devices: &[KeyboardDevice]) -> usize`
  - `pub fn effective_display_name(device: &KeyboardDevice, alias: Option<&str>, unnamed_fallback: &str) -> String`
  - `pub fn is_generic_usb_or_hid_name(name: &str) -> bool`

- [ ] **Step 1: Write failing tests in `src/model.rs`**

Cover:
1. `test_active_keyboard_count_excludes_phantom_and_disabled` *(Review Focus #4)* — list with 1 `Enabled`, 1 `Disabled`, 1 `Problem(10)`, and 14 `Disconnected` (`present = false`) returns `1`.
2. `test_classify_origin_internal_usb_bluetooth_and_hid` — `ACPI\MSI0007\...` → `(InternalPs2, true)`; `PS/2\...` → `(InternalPs2, true)`; `USB\VID_...` or removable policy `3` → `(ExternalUsb, false)`; `BTHENUM\...` → `(ExternalBluetooth, false)`; `HID\VID_3554...` with removal policy `1` (expect no removal) → `(HidAmbiguous, false)`.
3. `test_effective_display_name_priority` — non-empty trimmed alias beats `parent_product_name`; whitespace-only alias falls through to `parent_product_name`; `None` parent falls through to `friendly_name`; empty `friendly_name` returns `unnamed_fallback`.
4. `test_is_generic_usb_or_hid_name_filters_generic_labels` — `"HID Keyboard Device"`, `"USB Input Device"`, `"USB Composite Device"` return `true`; `"Keychron K2 Pro"` returns `false`.
5. `test_normalize_instance_id_uppercases_and_trims` — `" acpi\\msi0007\\4&2c29d78a&0 "` → `"ACPI\\MSI0007\\4&2C29D78A&0"`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test --lib model`
Expected: FAIL (module/functions not yet implemented).

- [ ] **Step 3: Implement `src/model.rs` and export in `src/lib.rs`**

Implement all types and pure helper functions with exact signatures above. Pin `CM_REMOVAL_POLICY_EXPECT_ORDERLY_REMOVAL = 2` and `CM_REMOVAL_POLICY_EXPECT_SURPRISE_REMOVAL = 3`.

- [ ] **Step 4: Run tests to verify pass**

Run: `cargo test --lib model`
Expected: PASS (5 tests passed).

- [ ] **Step 5: Commit**

```bash
git add src/lib.rs src/model.rs
git commit -m "feat(model): add keyboard domain types, origin classifier, and active counter"
```

---

### Task 3: Bilingual EN/ID Localization & Windows System Theme (`src/i18n.rs`, `src/theme.rs`)

**Files:**
- Create: `src/i18n.rs`
- Create: `src/theme.rs`
- Modify: `src/lib.rs` (export `pub mod i18n; pub mod theme;`)

**Interfaces:**
- Consumes: `iced::Theme`, `serde`, `windows-sys` (`Win32_Globalization`, `Win32_System_Registry`)
- Produces:
  - In `src/i18n.rs`:
    - `pub enum Language { En, Id }`
    - `pub enum LocalePref { Auto, En, Id }`
    - `pub enum TextKey { ... }` (complete enum of UI copy keys for header, tabs, filters, badges, modals, countdown, pending restart, restore panel, errors, tooltips)
    - `pub fn parse_locale_tag(tag: &str) -> Language`
    - `pub fn detect_windows_language() -> Language` (calls `GetUserDefaultLocaleName`, passes to `parse_locale_tag`)
    - `pub fn resolve_language(pref: LocalePref, system: Language) -> Language`
    - `pub fn tr(lang: Language, key: TextKey) -> &'static str`
  - In `src/theme.rs`:
    - `pub enum ThemePref { System, Light, Dark }`
    - `pub fn detect_windows_dark_mode() -> bool` (reads `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\AppsUseLightTheme`; `0` → `true`, `1` → `false`, missing/error → `true`)
    - `pub fn resolve_is_dark(pref: ThemePref, system_dark: bool) -> bool`
    - `pub fn keyguard_theme(pref: ThemePref, system_dark: bool) -> iced::Theme`
    - `pub struct PaletteTokens { pub surface: Color, pub card: Color, pub border: Color, pub pulse_border: Color, pub pulse_bg: Color, pub text_muted: Color, pub success: Color, pub warning: Color, pub danger: Color, pub info: Color }`
    - `pub fn palette_tokens(is_dark: bool) -> PaletteTokens`

- [ ] **Step 1: Write failing tests in `src/i18n.rs` and `src/theme.rs`**

Cover:
1. `test_parse_locale_tag_indonesia_vs_english` — `"id-ID"`, `"id"`, `"ID-id"` → `Language::Id`; `"en-US"`, `"ja-JP"`, `""` → `Language::En`.
2. `test_resolve_language_respects_override` — `LocalePref::Auto` uses system; `En`/`Id` overrides system.
3. `test_all_text_keys_non_empty_in_both_languages` — iterate `TextKey::ALL` and assert `!tr(En, k).trim().is_empty()` and `!tr(Id, k).trim().is_empty()`.
4. `test_resolve_is_dark_and_palette_contrast` — `ThemePref::System` follows `system_dark`; `Light` → `false`; `Dark` → `true`; `keyguard_theme` constructs valid Light/Dark custom themes.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test --lib i18n` and `cargo test --lib theme`
Expected: FAIL.

- [ ] **Step 3: Implement `src/i18n.rs` and `src/theme.rs`**

Implement Windows locale query (`GetUserDefaultLocaleName`), registry theme query (`RegGetValueW` for `AppsUseLightTheme`), full EN & ID copy tables, and custom high-contrast `iced::Theme::custom` palettes + `PaletteTokens`.

- [ ] **Step 4: Run tests to verify pass**

Run: `cargo test --lib i18n` and `cargo test --lib theme`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/lib.rs src/i18n.rs src/theme.rs
git commit -m "feat(i18n,theme): add EN/ID localization and Windows Light/Dark theme detection"
```

---

### Task 4: Persistent State, Custom Aliases, Action History & Export (`src/storage.rs`)

**Files:**
- Create: `src/storage.rs`
- Modify: `src/lib.rs` (export `pub mod storage;`)

**Interfaces:**
- Consumes: `crate::model::{ActionKind, KeyboardDevice, normalize_instance_id}`, `crate::i18n::LocalePref`, `crate::theme::ThemePref`, `chrono`, `serde`, `serde_json`
- Produces (in `src/storage.rs`):
  - `pub const MAX_HISTORY_ENTRIES: usize = 200;`
  - `pub struct HistoryEntry { pub timestamp_utc: String, pub action: ActionKind, pub instance_id: String, pub display_name: String, pub outcome: String, pub exit_code: Option<i32>, pub detail: String }`
  - `pub struct PersistedState { pub schema_version: u32, pub language: LocalePref, pub theme: ThemePref, pub aliases: BTreeMap<String, String>, pub managed_disabled_ids: BTreeSet<String>, pub history: Vec<HistoryEntry> }`
  - `pub struct LoadReport { pub state: PersistedState, pub recovered_from_corruption: bool }`
  - `pub fn default_state_path() -> PathBuf` (`%LOCALAPPDATA%\KeyGuard\state.json`, fallback `%TEMP%\KeyGuard\state.json`)
  - `pub fn load_state(path: &Path) -> LoadReport`
  - `pub fn save_state_atomic(path: &Path, state: &PersistedState) -> std::io::Result<()>`
  - `impl PersistedState` helpers: `set_alias(&mut self, instance_id: &str, alias: &str)`, `alias_for(&self, instance_id: &str) -> Option<&str>`, `mark_disabled(&mut self, instance_id: &str)`, `mark_enabled(&mut self, instance_id: &str)`, `is_managed_disabled(&self, instance_id: &str) -> bool`, `push_history(&mut self, entry: HistoryEntry)` (enforces `MAX_HISTORY_ENTRIES`)
  - `pub fn format_export_json(state: &PersistedState, devices: &[KeyboardDevice]) -> Result<String, serde_json::Error>`
  - `pub fn format_export_txt(state: &PersistedState, devices: &[KeyboardDevice]) -> String`

- [ ] **Step 1: Write failing tests in `src/storage.rs`**

Cover (using unique temp dirs under `std::env::temp_dir()`):
1. `test_load_missing_file_returns_clean_defaults` — missing path returns `schema_version == 1`, `recovered_from_corruption == false`.
2. `test_load_corrupt_json_backs_up_and_returns_defaults` *(Review Focus #1)* — write `"{broken json"` to `state.json`, call `load_state`, assert `recovered_from_corruption == true`, `state == Default`, and `state.json.corrupt.bak` exists with original bytes.
3. `test_save_state_atomic_creates_parent_and_round_trips` — save to nested non-existent directory, verify `.tmp` does not remain, reload and assert equality across `aliases`, `managed_disabled_ids`, `history`, `language`, `theme`.
4. `test_aliases_and_managed_ids_are_case_normalized_and_history_capped` — setting alias with whitespace trims or removes if empty; lowercase ID lookup matches uppercase stored key; pushing 205 history entries keeps latest `200`.
5. `test_format_export_json_and_txt_contain_devices_and_history` — JSON parses cleanly and TXT includes device Instance ID and history timestamp/outcome.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test --lib storage`
Expected: FAIL.

- [ ] **Step 3: Implement `src/storage.rs`**

Implement atomic save using `<file>.tmp` → `sync_all()` → Windows-safe replace (`std::fs::rename`, handling existing target by removing/replacing via `MoveFileExW(..., MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)` so replacement is atomic on Windows!). Implement corrupt backup to `state.json.corrupt.bak` and JSON/TXT formatters.

- [ ] **Step 4: Run tests to verify pass**

Run: `cargo test --lib storage`
Expected: PASS (5 tests passed).

- [ ] **Step 5: Commit**

```bash
git add src/lib.rs src/storage.rs
git commit -m "feat(storage): add atomic AppData state persistence, corrupt recovery, and log export"
```

---

### Task 5: PnPUtil Executor, Backend Trait & System Helpers (`src/backend/mod.rs`, `src/backend/pnputil.rs`)

**Files:**
- Create: `src/backend/mod.rs`
- Create: `src/backend/pnputil.rs`
- Modify: `src/lib.rs` (export `pub mod backend;`)

**Interfaces:**
- Consumes: `crate::model::{ActionKind, ActionOutcome, KeyboardDevice, OsCapabilities}`, `windows-sys`
- Produces:
  - In `src/backend/pnputil.rs`:
    - `pub const EXIT_SUCCESS: i32 = 0;`
    - `pub const EXIT_REBOOT_REQUIRED: i32 = 3010;`
    - `pub fn parse_pnputil_force_support(help_output: &str) -> bool`
    - `pub fn build_pnputil_args(action: ActionKind, instance_id: &str, use_force: bool) -> Vec<String>`
    - `pub fn classify_pnputil_exit(action: ActionKind, is_critical_input: bool, supports_force: bool, exit_code: i32, output: String) -> ActionOutcome`
    - `pub fn detect_os_capabilities() -> OsCapabilities`
    - `pub fn run_pnputil_action(action: ActionKind, instance_id: &str, is_critical_input: bool, supports_force: bool) -> ActionOutcome` (uses `Command::new(pnputil_path)` + `.creation_flags(0x0800_0000)`)
    - `pub fn launch_osk() -> Result<(), String>`
    - `pub fn trigger_windows_restart() -> Result<(), String>`
  - In `src/backend/mod.rs`:
    - `pub trait KeyboardBackend: Send + Sync { fn os_capabilities(&self) -> OsCapabilities; fn enumerate_keyboards(&self) -> Result<Vec<KeyboardDevice>, String>; fn execute_action(&self, action: ActionKind, device: &KeyboardDevice, supports_force: bool) -> ActionOutcome; fn launch_osk(&self) -> Result<(), String>; fn restart_windows(&self) -> Result<(), String>; }`
    - `pub struct Win32Backend` (wired to `pnputil` now and `setupapi` in Task 6)

- [ ] **Step 1: Write failing tests in `src/backend/pnputil.rs`**

Cover:
1. `test_parse_pnputil_force_support_case_insensitive_and_boundary` — detects `/force` and `/FORCE` in help output (even surrounded by non-English localized text); rejects `/forced` or help text without `/force`.
2. `test_build_pnputil_args_disable_enable_and_force` — Disable+force → `["/disable-device", id, "/force"]`; Disable without force → `["/disable-device", id]`; Enable ignores force → `["/enable-device", id]`.
3. `test_classify_pnputil_exit_zero_and_3010` — `0` → `Applied`; `3010` → `RebootRequired` regardless of stdout text.
4. `test_non_force_os_critical_failure_maps_to_needs_win11_force_ignoring_localized_stdout` *(Review Focus #5)* — `ActionKind::Disable`, `is_critical_input = true`, `supports_force = false`, exit code `5` (or `50`), non-English localized stdout `"Akses ditolak / Fehler"` → `ActionOutcome::NeedsWin11Force { exit_code, .. }`; same on non-critical USB device → `ActionOutcome::Failed`.
5. `test_non_force_os_critical_success_still_applies` — if Windows 10 allows disable without `/force` (exit `0` or `3010`), returns `Applied` / `RebootRequired` (proving "try first, then explain" contract!).

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test --lib backend::pnputil`
Expected: FAIL.

- [ ] **Step 3: Implement `src/backend/pnputil.rs` and `src/backend/mod.rs`**

Implement `pnputil_path()` using `%SystemRoot%\System32\pnputil.exe`, hidden process execution with `std::os::windows::process::CommandExt::creation_flags(0x0800_0000)`, OS version reading from registry `HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion` (`CurrentMajorVersionNumber`, `CurrentMinorVersionNumber`, `CurrentBuildNumber`), `launch_osk()` (`%SystemRoot%\System32\osk.exe`), and `trigger_windows_restart()` (`%SystemRoot%\System32\shutdown.exe /r /t 0`).

- [ ] **Step 4: Run tests to verify pass**

Run: `cargo test --lib backend::pnputil`
Expected: PASS (5 tests passed).

- [ ] **Step 5: Commit**

```bash
git add src/lib.rs src/backend/mod.rs src/backend/pnputil.rs
git commit -m "feat(backend): add KeyboardBackend trait and hidden pnputil executor"
```

---

### Task 6: Win32 Native Keyboard Enumeration & Parent USB Name Resolution (`src/backend/setupapi.rs`)

**Files:**
- Create: `src/backend/setupapi.rs`
- Modify: `src/backend/mod.rs` (connect `Win32Backend::enumerate_keyboards` to `setupapi::enumerate_keyboards`)

**Interfaces:**
- Consumes: `crate::model::{KeyboardDevice, DeviceStatus, classify_origin, is_generic_usb_or_hid_name}`, `windows-sys` (`Win32_Devices_DeviceAndDriverInstallation`, `Win32_Devices_Properties`)
- Produces:
  - `pub fn enumerate_keyboards() -> Result<Vec<KeyboardDevice>, String>` in `src/backend/setupapi.rs`
  - `pub(crate) fn status_from_devnode(present: bool, problem_code: u32) -> DeviceStatus`
  - `pub(crate) fn pick_best_parent_name(candidates: &[String]) -> Option<String>`

- [ ] **Step 1: Write failing unit tests + read-only live smoke test in `src/backend/setupapi.rs`**

Cover:
1. `test_status_from_devnode_maps_enabled_disabled_problem_and_phantom` — `(true, 0)` → `Enabled`; `(true, 22)` → `Disabled`; `(true, 10)` → `Problem(10)`; `(false, 45)` → `Disconnected`; `(false, 0)` → `Disconnected`.
2. `test_pick_best_parent_name_skips_generic_names` — `["HID Keyboard Device", "USB Input Device", "Keychron K2", "USB Composite Device"]` → `Some("Keychron K2")`; all-generic list → `None`.
3. `test_enumerate_keyboards_live_readonly_succeeds` — calls `enumerate_keyboards()` (strictly read-only!), asserts `Ok(list)`, every entry has a non-empty `instance_id`, and deterministic sorting (active/present first, then by name & InstanceId).

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test --lib backend::setupapi`
Expected: FAIL.

- [ ] **Step 3: Implement `src/backend/setupapi.rs` and wire into `Win32Backend`**

Implementation details:
- Call `SetupDiGetClassDevsW(&GUID_DEVCLASS_KEYBOARD, null(), null_mut(), 0)` (NO `DIGCF_PRESENT` flag) and wrap the `HDEVINFO` in a RAII drop guard calling `SetupDiDestroyDeviceInfoList`.
- For each `SP_DEVINFO_DATA`:
  - Read `InstanceId` (`SetupDiGetDeviceInstanceIdW`).
  - Query `CM_Get_DevNode_Status(&mut status_flags, &mut problem_code, dev_inst, 0)`:
    - `CR_SUCCESS`: `present = true`, map `problem_code` (`CM_PROB_DISABLED = 22`, `CM_PROB_PHANTOM = 45`).
    - `CR_NO_SUCH_DEVNODE` / `CR_NO_SUCH_DEVINST`: `present = false`, `problem_code = 45`.
  - Read `FriendlyName` (try `DEVPKEY_Device_FriendlyName`, fallback `SPDRP_FRIENDLYNAME`, fallback `SPDRP_DEVICEDESC`), `Manufacturer` (`SPDRP_MFG`), `Enumerator` (`SPDRP_ENUMERATOR_NAME`), `HardwareIds` (`SPDRP_HARDWAREID` REG_MULTI_SZ), `RemovalPolicy` (`DEVPKEY_Device_RemovalPolicy`), and device's own `DEVPKEY_Device_BusReportedDeviceDesc`.
  - Walk up to 3 parent devnodes with `CM_Get_Parent`, reading `DEVPKEY_Device_BusReportedDeviceDesc`, `DEVPKEY_Device_FriendlyName`, `DEVPKEY_Device_DeviceDesc`, and `DEVPKEY_Device_EnumeratorName`; pass candidates through `pick_best_parent_name` and `classify_origin`.
- Sort results deterministically: `Enabled` → `Disabled` → `Problem` → `Disconnected`, then by `friendly_name` and `instance_id`.

- [ ] **Step 4: Run tests to verify pass**

Run: `cargo test --lib backend::setupapi`
Expected: PASS (3 tests passed, including live read-only enumeration on this laptop).

- [ ] **Step 5: Commit**

```bash
git add src/backend/mod.rs src/backend/setupapi.rs
git commit -m "feat(setupapi): implement native Win32 keyboard enumeration and parent USB name lookup"
```

---

### Task 7: Win32 Live Hotplug Watcher & Focused Raw Input Identify (`src/backend/hotplug.rs`, `src/backend/raw_input.rs`)

**Files:**
- Create: `src/backend/hotplug.rs`
- Create: `src/backend/raw_input.rs`
- Modify: `src/backend/mod.rs` (export `pub mod hotplug; pub mod raw_input;`)

**Interfaces:**
- Consumes: `iced::Subscription`, `windows-sys` (`Win32_Devices_DeviceAndDriverInstallation`, `Win32_UI_Input`, `Win32_UI_Shell`, `Win32_UI_WindowsAndMessaging`), `crate::model::normalize_instance_id`
- Produces:
  - In `src/backend/raw_input.rs`:
    - `pub fn normalize_raw_input_path(device_name: &str) -> Option<String>`
    - `pub struct RawInputGuard` (unregisters/removes subclass cleanly on drop)
    - `pub fn attach_raw_input_to_hwnd(hwnd: isize, tx: iced::futures::channel::mpsc::UnboundedSender<String>) -> Result<RawInputGuard, String>`
    - `pub fn raw_input_subscription(rx: Arc<Mutex<Option<iced::futures::channel::mpsc::UnboundedReceiver<String>>>>) -> iced::Subscription<String>`
  - In `src/backend/hotplug.rs`:
    - `pub fn hotplug_subscription() -> iced::Subscription<()>` (registers `CM_Register_Notification` for `GUID_DEVINTERFACE_KEYBOARD`, debounces bursts by `250ms`, unregisters cleanly when stream drops)

- [ ] **Step 1: Write failing tests in `src/backend/raw_input.rs`**

Cover:
1. `test_normalize_raw_input_path_handles_case_guids_and_malformed_inputs` *(Review Focus #2)*:
   - `r"\\?\ACPI#MSI0007#4&2c29d78a&0#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}"` → `Some("ACPI\\MSI0007\\4&2C29D78A&0")`
   - `r"\\?\HID#VID_3554&PID_F567&MI_00#7&21015942&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}"` → `Some("HID\\VID_3554&PID_F567&MI_00\\7&21015942&0&0000")`
   - `r"\??\USB#VID_046D&PID_C52B#6&1234&0&1#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}"` → `Some("USB\\VID_046D&PID_C52B\\6&1234&0&1")`
   - `""`, `"\\?\\"`, `"\\?\\ROOT#RDP_KBD#0000#{...}"` (virtual RDP/terminal services path or missing segments), `"invalid-no-prefix"` → `None` (no panic).

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test --lib backend::raw_input`
Expected: FAIL.

- [ ] **Step 3: Implement `src/backend/raw_input.rs` and `src/backend/hotplug.rs`**

Critical safety & privacy invariants:
- `raw_input.rs`:
  - `RAWINPUTDEVICE { usUsagePage: 0x01, usUsage: 0x06, dwFlags: 0, hwndTarget: hwnd }` — **explicitly `dwFlags = 0`** (NO `RIDEV_INPUTSINK`).
  - Subclass via `SetWindowSubclass(hwnd, Some(raw_input_subclass_proc), SUBCLASS_ID, state_ptr)`.
  - On `WM_INPUT`: call `GetRawInputData(lparam as HRAWINPUT, RID_HEADER, &mut header, &mut size, size_of::<RAWINPUTHEADER>() as u32)`. **Never pass `RID_INPUT` and never touch `RAWKEYBOARD`.**
  - Call `GetRawInputDeviceInfoW(header.hDevice, RIDI_DEVICENAME, ...)` → `normalize_raw_input_path` → send over non-blocking `iced::futures::channel::mpsc::UnboundedSender<String>::unbounded_send`.
  - Always chain to `DefSubclassProc(hwnd, msg, wparam, lparam)`.
  - On `WM_NCDESTROY`: free boxed state pointer cleanly via `RemoveWindowSubclass`.
- `hotplug.rs`:
  - Call `CM_Register_Notification` with `CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE` and `GUID_DEVINTERFACE_KEYBOARD`, sending signals to a lightweight debouncer thread (`std::sync::mpsc::Receiver::recv_timeout(Duration::from_millis(250))`) that forwards debounced `()` events into `iced::futures::channel::mpsc::UnboundedSender<()>` for `iced::Subscription`.

- [ ] **Step 4: Run tests to verify pass**

Run: `cargo test --lib backend::raw_input`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/backend/mod.rs src/backend/hotplug.rs src/backend/raw_input.rs
git commit -m "feat(backend): add debounced Win32 hotplug watcher and focused RID_HEADER Raw Input"
```

---

### Task 8: Pure Application State Machine & Anti-Lockout Safety Rules (`src/state.rs`)

**Files:**
- Create: `src/state.rs`
- Modify: `src/lib.rs` (export `pub mod state;`)

**Interfaces:**
- Consumes: `crate::model::*`, `crate::i18n::*`, `crate::theme::*`, `crate::storage::*`, `crate::backend::KeyboardBackend`
- Produces (in `src/state.rs`):
  - `pub const AUTO_REVERT_SECONDS: u8 = 15;`
  - `pub const PULSE_DURATION_SECS: u64 = 2;`
  - `pub enum ActiveTab { Devices, History }`
  - `pub enum ToastLevel { Info, Success, Warning, Error }`
  - `pub struct ToastBanner { pub level: ToastLevel, pub message: String }`
  - `pub struct RevertCountdown { pub instance_id: String, pub display_name: String, pub seconds_left: u8 }`
  - `pub enum ModalState { None, ConfirmDisable { device: KeyboardDevice, requires_force: bool, is_last_keyboard: bool, force_checked: bool, typed_confirm: String }, ConfirmRestart }`
  - `pub enum SideEffect { None, CloseWindow(iced::window::Id), CopyClipboard(String), ExportDialog { format: ExportFormat, content: String } }`
  - `pub enum ExportFormat { Json, Txt }`
  - `pub struct AppState { ... }` (holds `backend: Arc<dyn KeyboardBackend>`, `state_path: PathBuf`, `persisted: PersistedState`, `devices: Vec<KeyboardDevice>`, `capabilities: OsCapabilities`, `system_language: Language`, `system_dark: bool`, `active_tab: ActiveTab`, `show_disconnected: bool`, `expanded_details: BTreeSet<String>`, `editing_alias: Option<(String, String)>`, `pulsed_device: Option<(String, Instant)>`, `countdown: Option<RevertCountdown>`, `pending_restart_ids: BTreeSet<String>`, `modal: ModalState`, `toast: Option<ToastBanner>` )
  - `pub enum Message { RefreshDevices, HotplugDetected, RawInputIdentified(String), TickSecond, ToggleShowDisconnected(bool), SelectTab(ActiveTab), CycleTheme, ToggleLanguage, LaunchOsk, ToggleDetails(String), CopyDiagnostics(String), StartEditAlias(String), EditAliasChanged(String), SaveAlias, CancelEditAlias, RequestDisable(String), RequestEnable(String), ModalForceToggled(bool), ModalTypedConfirmChanged(String), ConfirmDisableAction, CancelModal, KeepDisabled, RevertCountdownNow, UndoPendingRestart(String), RequestRestartModal, ConfirmRestartWindows, RestoreAllDisabled, RequestExport(ExportFormat), ExportCompleted(Result<String, String>), DismissToast, CloseRequested(iced::window::Id) }`
  - `impl AppState`:
    - `pub fn new(backend: Arc<dyn KeyboardBackend>, state_path: PathBuf, system_language: Language, system_dark: bool) -> Self`
    - `pub fn update(&mut self, message: Message) -> SideEffect`
    - `pub fn visible_devices(&self) -> Vec<&KeyboardDevice>`
    - `pub fn disabled_devices(&self) -> Vec<&KeyboardDevice>`
    - `pub fn can_confirm_disable(&self) -> bool`
    - `pub fn current_language(&self) -> Language`
    - `pub fn current_is_dark(&self) -> bool`

- [ ] **Step 1: Write failing tests in `src/state.rs` with a `MockBackend`**

Build a local `#[cfg(test)] struct MockBackend` (recording executed actions, configurable device list & scripted outcomes, never touching real OS) and write tests pinning every critical workflow:
1. `test_default_filter_hides_disconnected_and_toggle_shows_all` — 2 present + 14 disconnected → `visible_devices().len() == 2`; after `ToggleShowDisconnected(true)` → `16`.
2. `test_disable_with_other_active_keyboard_starts_15s_countdown_and_reverts_on_zero` — 2 active keyboards; `RequestDisable` opens normal modal (`is_last_keyboard == false`); confirm with `Applied` starts `countdown.seconds_left == 15`; 15 × `TickSecond` triggers `ActionKind::Enable` on `MockBackend`, clears `countdown`, removes ID from `managed_disabled_ids`, and records history.
3. `test_keep_disabled_cancels_countdown_and_persists_managed_id` — clicking `KeepDisabled` clears `countdown` without calling `Enable`, keeps ID in `managed_disabled_ids`.
4. `test_last_active_keyboard_requires_typed_disable_confirmation` *(Review Focus #4)* — 1 active + 14 disconnected → `RequestDisable` sets `is_last_keyboard == true`; `can_confirm_disable()` is `false` until `typed_confirm == "DISABLE"` (and `force_checked == true` when critical + `/force`).
5. `test_close_request_during_countdown_reverts_and_blocks_if_revert_fails` *(Review Focus #3)*:
   - Case A: countdown active + `MockBackend` Enable returns `Applied` → `CloseRequested(id)` calls Enable and returns `SideEffect::CloseWindow(id)`.
   - Case B: countdown active + `MockBackend` Enable returns `Failed` → `CloseRequested(id)` returns `SideEffect::None` and sets error `ToastBanner` (refuses to silently close!).
   - Case C: `RequestDisable` while countdown active is blocked with warning toast.
6. `test_exit_3010_skips_countdown_marks_pending_restart_and_allows_undo` — `RebootRequired` leaves `countdown == None`, inserts ID into `pending_restart_ids`; `UndoPendingRestart` calls `Enable` and clears pending restart badge.
7. `test_restore_all_disabled_enables_both_keyguard_and_external_disabled_devices` — 2 disabled devices (1 in `managed_disabled_ids`, 1 disabled externally) → `RestoreAllDisabled` invokes `Enable` on both, clears `managed_disabled_ids`, logs both to history.
8. `test_raw_input_identified_matches_case_insensitively_and_expires` — `RawInputIdentified("acpi\\msi0007\\4&2c29d78a&0")` sets `pulsed_device` matching `ACPI\MSI0007\4&2C29D78A&0`.
9. `test_needs_win11_force_shows_compatibility_warning_without_starting_countdown` — Win 10 non-`/force` critical failure shows warning toast and does not start countdown or mark disabled.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test --lib state`
Expected: FAIL.

- [ ] **Step 3: Implement `src/state.rs`**

Implement `AppState::new`, `AppState::update`, and helper selectors cleanly, keeping all `iced` side effects abstracted as `SideEffect` so every single branch stays pure and deterministic under `cargo test`.

- [ ] **Step 4: Run tests to verify pass**

Run: `cargo test --lib state`
Expected: PASS (9 tests passed).

- [ ] **Step 5: Commit**

```bash
git add src/lib.rs src/state.rs
git commit -m "feat(state): implement KeyGuard TEA state machine and anti-lockout safety rules"
```

---

### Task 9: `iced` UI Views, Main Wiring, Release Build & Bilingual Documentation (`src/ui/*.rs`, `src/main.rs`, `README.md`)

**Files:**
- Create: `src/ui/mod.rs`
- Create: `src/ui/devices_view.rs`
- Create: `src/ui/history_view.rs`
- Create: `src/ui/modals.rs`
- Modify: `src/lib.rs` (export `pub mod ui;`)
- Modify: `src/main.rs`
- Create: `README.md`

**Interfaces:**
- Consumes: `crate::state::{AppState, Message, SideEffect, ActiveTab, ModalState, ExportFormat}`, `crate::i18n::{tr, TextKey}`, `crate::theme::{keyguard_theme, palette_tokens}`, `crate::backend::{Win32Backend, hotplug, raw_input}`, `crate::icon::window_icon_rgba`, `iced 0.14.0`, `rfd 0.18`
- Produces:
  - `pub fn view(state: &AppState) -> iced::Element<'_, Message>` in `src/ui/mod.rs`
  - Complete executable `target/release/keyguard.exe`

- [ ] **Step 1: Implement `src/ui/devices_view.rs`, `src/ui/history_view.rs`, `src/ui/modals.rs`, and `src/ui/mod.rs`**

Build clean, crisp, Windows-11-inspired `iced` views:
- **`src/ui/mod.rs`**: Compact header (title `KeyGuard`, OS capability pill, OSK button, Refresh button, Theme cycle button, EN/ID toggle button), global banner slot (15s countdown with Keep / Revert buttons, Pending Restart banner with Undo / Restart buttons, dismissible toast banner), tab switcher (`Devices` | `History & Restore`), and modal backdrop overlay when `ModalState != None`.
- **`src/ui/devices_view.rs`**: Active keyboard counter pill, Raw Input hint badge (*"Press any key to highlight"*), `Show disconnected devices (N)` toggle, scrollable keyboard cards with Display Name, origin badge (`Internal PS/2` / `External USB` / `Bluetooth` / `HID`), status badge (`Active` / `Disabled` / `Pending Restart` / `Disconnected`), Raw Input live highlight border + `Key Pressed` pulse pill, inline Alias editor, primary `Disable`/`Enable` button, and expandable diagnostics drawer (Instance ID, Manufacturer, Enumerator, Parent Product Name, Problem Code, Hardware IDs, `Copy Diagnostics` button).
- **`src/ui/history_view.rs`**: Disabled keyboards recovery section tagging each item (`Disabled by KeyGuard` vs `Disabled externally`) + prominent `1-Click Restore All` button; history log list with timestamps/outcomes + `Export JSON` and `Export TXT` buttons.
- **`src/ui/modals.rs`**: Adaptive Disable confirmation modal (normal vs `/force` checkbox vs last-keyboard red warning + `Open OSK` button + `DISABLE` text input), and Restart Windows confirmation modal.

- [ ] **Step 2: Wire `src/main.rs` with `iced::application`**

In `src/main.rs` (with `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]` so release builds never open a console window):
- Boot `AppState::new(Arc::new(Win32Backend::new()), default_state_path(), detect_windows_language(), detect_windows_dark_mode())`.
- Configure `iced::application(boot, update, view)`:
  - `.title("KeyGuard")`
  - `.theme(|s| keyguard_theme(s.persisted.theme, s.system_dark))`
  - `.subscription(subscription)` combining:
    - `iced::window::close_requests().map(Message::CloseRequested)`
    - `hotplug::hotplug_subscription().map(|_| Message::HotplugDetected)`
    - `raw_input` unbounded channel stream → `Message::RawInputIdentified`
    - `iced::time::every(Duration::from_secs(1)).map(|_| Message::TickSecond)` (active whenever `countdown.is_some()` or `pulsed_device.is_some()`)
  - `.exit_on_close_request(false)`
  - `.window(iced::window::Settings { size: Size::new(780.0, 620.0), min_size: Some(Size::new(660.0, 500.0)), icon: Some(window_icon_rgba -> from_rgba), ..Default::default() })`
  - `.centered()`
- On startup `Task`: obtain the main window `Id` (`iced::window::oldest()`), call `iced::window::run(id, ...)` to extract the Win32 `HWND` and attach `raw_input::attach_raw_input_to_hwnd`.
- Map `SideEffect`:
  - `CloseWindow(id)` → `iced::window::close(id)`
  - `CopyClipboard(text)` → `iced::clipboard::write(text)`
  - `ExportDialog { format, content }` → async `Task::perform` opening `rfd::AsyncFileDialog` and writing the chosen `.json` or `.txt` file.

- [ ] **Step 3: Run full test suite and debug check**

Run: `cargo test`
Expected: ALL unit tests pass across `icon`, `model`, `i18n`, `theme`, `storage`, `backend::pnputil`, `backend::setupapi`, `backend::raw_input`, and `state`.

- [ ] **Step 4: Build optimized release executable and verify binary metadata**

Run:
```powershell
cargo build --release
Get-Item .\target\release\keyguard.exe | Select-Object Name, Length, LastWriteTime
```
Verify `target\release\keyguard.exe` exists, compiles cleanly with zero warnings, embeds `requireAdministrator` manifest (check string presence or `mt`/PowerShell byte scan for `requireAdministrator`), and has compact binary size.

- [ ] **Step 5: Write bilingual `README.md` (EN & ID)**

Document:
- What KeyGuard does and how it improves on `legacy/Keyboard-Internal-Manager-v2.bat`
- Safety guarantees (anti-lockout, 15s auto-revert, close-guard, privacy-safe `RID_HEADER` Raw Input, Windows 10 vs Windows 11 22H2+ `/force` explanation)
- How to build from source (`cargo build --release`) and test safely (`cargo test`)
- Manual end-to-end verification checklist for users testing on real laptops

- [ ] **Step 6: Commit**

```bash
git add src/ README.md
git commit -m "feat(ui): complete KeyGuard iced GUI, main wiring, and documentation"
```

---

## Manual End-to-End Verification Checklist (Post-Build, User-Run)

*Automated tests intentionally mock all destructive operations. After `cargo build --release`, verify on a real laptop (with an external USB keyboard plugged in):*

1. Double-clicking `target\release\keyguard.exe` triggers a single UAC Admin prompt, displays custom KeyGuard icon in taskbar/titlebar, and opens with zero flashing CMD/PowerShell console windows.
2. Only connected keyboards appear by default (e.g., 2 active out of 16 total); toggling *"Show disconnected devices"* reveals the phantom devices.
3. Pressing any key on the external USB keyboard or internal PS/2 keyboard highlights the corresponding card immediately while KeyGuard is focused (and does nothing when KeyGuard is unfocused).
4. Setting a Custom Alias persists across app restarts (`%LOCALAPPDATA%\KeyGuard\state.json`).
5. Unplugging and re-plugging an external USB keyboard refreshes the list automatically within ~0.5s.
6. Clicking Disable on a keyboard triggers the adaptive modal; if exit code is `0`, the 15s countdown banner appears and auto-reverts if ignored or if the window close button `X` is clicked; if exit code is `3010`, the `Pending Restart` badge and `Undo` / `Restart Windows` buttons appear instead.
7. Clicking **OSK**, **Copy Diagnostics**, **Theme toggle**, **EN/ID toggle**, **1-Click Restore**, and **Export JSON/TXT** all work as specified.
