//! Atomic persistent application state, corrupt-file recovery, custom aliases,
//! bounded action history, and diagnostic JSON/TXT export.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::fs::File;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::i18n::LocalePref;
use crate::model::{
    ActionKind, DeviceOrigin, DeviceStatus, KeyboardDevice, effective_display_name,
    normalize_instance_id,
};
use crate::theme::ThemePref;

/// Current persisted schema version written to `state.json`.
pub const CURRENT_SCHEMA_VERSION: u32 = 1;

/// Maximum number of action history entries retained in [`PersistedState::history`].
pub const MAX_HISTORY_ENTRIES: usize = 200;

/// Single device action record persisted in [`PersistedState::history`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub timestamp_utc: String,
    pub action: ActionKind,
    pub instance_id: String,
    pub display_name: String,
    pub outcome: String,
    pub exit_code: Option<i32>,
    pub detail: String,
}

/// Application preferences, user aliases, KeyGuard-managed disabled IDs, and bounded action log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedState {
    pub schema_version: u32,
    #[serde(default)]
    pub language: LocalePref,
    #[serde(default)]
    pub theme: ThemePref,
    #[serde(default)]
    pub aliases: BTreeMap<String, String>,
    #[serde(default)]
    pub managed_disabled_ids: BTreeSet<String>,
    #[serde(default)]
    pub history: Vec<HistoryEntry>,
}

impl Default for PersistedState {
    fn default() -> Self {
        Self {
            schema_version: CURRENT_SCHEMA_VERSION,
            language: LocalePref::Auto,
            theme: ThemePref::System,
            aliases: BTreeMap::new(),
            managed_disabled_ids: BTreeSet::new(),
            history: Vec::new(),
        }
    }
}

/// Result returned by [`load_state`], indicating whether corrupt state was backed up and reset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadReport {
    pub state: PersistedState,
    pub recovered_from_corruption: bool,
}

impl PersistedState {
    /// Stores a trimmed custom alias for `instance_id` (normalized to uppercase),
    /// or removes the alias when `alias` is empty after trimming.
    pub fn set_alias(&mut self, instance_id: &str, alias: &str) {
        let key = normalize_instance_id(instance_id);
        if key.is_empty() {
            return;
        }

        let trimmed = alias.trim();
        if trimmed.is_empty() {
            self.aliases.remove(&key);
        } else {
            self.aliases.insert(key, trimmed.to_string());
        }
    }

    /// Looks up the custom alias for `instance_id` using case-normalized matching.
    pub fn alias_for(&self, instance_id: &str) -> Option<&str> {
        let key = normalize_instance_id(instance_id);
        if key.is_empty() {
            return None;
        }

        self.aliases
            .get(&key)
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
    }

    /// Records `instance_id` (normalized to uppercase) as disabled by KeyGuard.
    pub fn mark_disabled(&mut self, instance_id: &str) {
        let key = normalize_instance_id(instance_id);
        if !key.is_empty() {
            self.managed_disabled_ids.insert(key);
        }
    }

    /// Removes `instance_id` (normalized to uppercase) from KeyGuard's managed disabled set.
    pub fn mark_enabled(&mut self, instance_id: &str) {
        let key = normalize_instance_id(instance_id);
        if !key.is_empty() {
            self.managed_disabled_ids.remove(&key);
        }
    }

    /// Returns `true` when `instance_id` is recorded as disabled by KeyGuard.
    pub fn is_managed_disabled(&self, instance_id: &str) -> bool {
        let key = normalize_instance_id(instance_id);
        !key.is_empty() && self.managed_disabled_ids.contains(&key)
    }

    /// Appends `entry` in chronological order (oldest first, newest last) and trims
    /// the oldest entries so at most [`MAX_HISTORY_ENTRIES`] remain.
    pub fn push_history(&mut self, entry: HistoryEntry) {
        self.history.push(entry);
        if self.history.len() > MAX_HISTORY_ENTRIES {
            let excess = self.history.len() - MAX_HISTORY_ENTRIES;
            self.history.drain(..excess);
        }
    }

    /// Canonicalizes deserialized or hand-edited state in place:
    /// - Normalizes alias keys via [`normalize_instance_id`], trims alias values,
    ///   drops empty keys/values, and deterministically prefers already-canonical
    ///   uppercase keys when case-colliding entries exist.
    /// - Normalizes `managed_disabled_ids` via [`normalize_instance_id`] and drops empty IDs.
    /// - Caps `history` to the newest [`MAX_HISTORY_ENTRIES`] entries.
    pub fn normalize(&mut self) {
        let mut normalized_aliases = BTreeMap::new();
        let mut canonical_keys = BTreeSet::new();

        for (raw_key, raw_value) in std::mem::take(&mut self.aliases) {
            let key = normalize_instance_id(&raw_key);
            let value = raw_value.trim();
            if key.is_empty() || value.is_empty() {
                continue;
            }

            if raw_key == key {
                canonical_keys.insert(key.clone());
                normalized_aliases.insert(key, value.to_string());
            } else if !canonical_keys.contains(&key) {
                normalized_aliases
                    .entry(key)
                    .or_insert_with(|| value.to_string());
            }
        }
        self.aliases = normalized_aliases;

        self.managed_disabled_ids = std::mem::take(&mut self.managed_disabled_ids)
            .into_iter()
            .map(|id| normalize_instance_id(&id))
            .filter(|id| !id.is_empty())
            .collect();

        if self.history.len() > MAX_HISTORY_ENTRIES {
            let excess = self.history.len() - MAX_HISTORY_ENTRIES;
            self.history.drain(..excess);
        }
    }
}

/// Resolves the state file location from an optional `LOCALAPPDATA` value,
/// falling back to `<temp_dir>\KeyGuard\state.json` when unset or empty.
fn resolve_state_path(local_app_data: Option<&OsStr>) -> PathBuf {
    let base = local_app_data
        .filter(|raw| !raw.is_empty() && !raw.to_string_lossy().trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);

    base.join("KeyGuard").join("state.json")
}

/// Returns KeyGuard's default persisted state path: `%LOCALAPPDATA%\KeyGuard\state.json`,
/// falling back to `%TEMP%\KeyGuard\state.json` if `LOCALAPPDATA` is unset or empty.
pub fn default_state_path() -> PathBuf {
    resolve_state_path(std::env::var_os("LOCALAPPDATA").as_deref())
}

fn append_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

fn tmp_state_path(path: &Path) -> PathBuf {
    append_suffix(path, ".tmp")
}

fn corrupt_backup_path(path: &Path) -> PathBuf {
    append_suffix(path, ".corrupt.bak")
}

#[cfg(windows)]
fn encode_wide_nul(path: &Path) -> io::Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;

    let mut wide = Vec::new();
    for unit in path.as_os_str().encode_wide() {
        if unit == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "path contains an interior NUL character",
            ));
        }
        wide.push(unit);
    }
    wide.push(0);
    Ok(wide)
}

/// Atomically replaces `dst` with `src`, overwriting an existing `dst` cleanly.
#[cfg(windows)]
fn replace_file_atomic(src: &Path, dst: &Path) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };

    let src_wide = encode_wide_nul(src)?;
    let dst_wide = encode_wide_nul(dst)?;

    // SAFETY: `src_wide` and `dst_wide` are valid, NUL-terminated UTF-16 buffers that
    // remain alive for the entire duration of `MoveFileExW`.
    let ok = unsafe {
        MoveFileExW(
            src_wide.as_ptr(),
            dst_wide.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };

    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn replace_file_atomic(src: &Path, dst: &Path) -> io::Result<()> {
    std::fs::rename(src, dst)
}

fn backup_corrupt_file(path: &Path) {
    let backup = corrupt_backup_path(path);
    if replace_file_atomic(path, &backup).is_err() && std::fs::copy(path, &backup).is_ok() {
        let _ = std::fs::remove_file(path);
    }
}

/// Loads [`PersistedState`] from `path`, never panicking on missing or corrupt files.
///
/// - Missing file -> returns clean defaults with `recovered_from_corruption = false`.
/// - Corrupt JSON, invalid/unsupported schema, or unreadable file -> backs up the
///   corrupt file to `<filename>.corrupt.bak` (overwriting any previous backup) and
///   returns clean defaults with `recovered_from_corruption = true`.
pub fn load_state(path: &Path) -> LoadReport {
    let raw = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return LoadReport {
                state: PersistedState::default(),
                recovered_from_corruption: false,
            };
        }
        Err(_) => {
            backup_corrupt_file(path);
            return LoadReport {
                state: PersistedState::default(),
                recovered_from_corruption: true,
            };
        }
    };

    let json_bytes = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&raw);
    match serde_json::from_slice::<PersistedState>(json_bytes) {
        Ok(mut state) if state.schema_version == CURRENT_SCHEMA_VERSION => {
            state.normalize();
            LoadReport {
                state,
                recovered_from_corruption: false,
            }
        }
        _ => {
            backup_corrupt_file(path);
            LoadReport {
                state: PersistedState::default(),
                recovered_from_corruption: true,
            }
        }
    }
}

/// Atomically writes `state` as pretty JSON to `path` via a sibling `.tmp` file.
///
/// Ensures parent directories exist, flushes and calls `sync_all()` on the temporary
/// file, closes the handle, and replaces `path` atomically (`MoveFileExW` on Windows).
/// Cleans up the `.tmp` file if any step fails after creating it.
pub fn save_state_atomic(path: &Path, state: &PersistedState) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }

    let bytes = serde_json::to_vec_pretty(state)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;

    let tmp_path = tmp_state_path(path);
    let mut file = File::create(&tmp_path)?;
    let write_result: io::Result<()> = (|| {
        file.write_all(&bytes)?;
        file.flush()?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);

    if let Err(err) = write_result {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = replace_file_atomic(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }

    Ok(())
}

#[derive(Serialize)]
struct ExportPayload<'a> {
    exported_at_utc: String,
    schema_version: u32,
    language: LocalePref,
    theme: ThemePref,
    aliases: &'a BTreeMap<String, String>,
    managed_disabled_ids: &'a BTreeSet<String>,
    devices: &'a [KeyboardDevice],
    history: &'a [HistoryEntry],
}

/// Formats the current device snapshot, persisted preferences/aliases/managed IDs,
/// and action history as pretty-printed JSON with an RFC3339 UTC export timestamp.
pub fn format_export_json(
    state: &PersistedState,
    devices: &[KeyboardDevice],
) -> Result<String, serde_json::Error> {
    let payload = ExportPayload {
        exported_at_utc: Utc::now().to_rfc3339(),
        schema_version: state.schema_version,
        language: state.language,
        theme: state.theme,
        aliases: &state.aliases,
        managed_disabled_ids: &state.managed_disabled_ids,
        devices,
        history: &state.history,
    };

    serde_json::to_string_pretty(&payload)
}

fn format_status(status: DeviceStatus) -> String {
    match status {
        DeviceStatus::Enabled => "Enabled".to_string(),
        DeviceStatus::Disabled => "Disabled".to_string(),
        DeviceStatus::Problem(code) => format!("Problem({code})"),
        DeviceStatus::Disconnected => "Disconnected".to_string(),
    }
}

fn format_origin(origin: DeviceOrigin) -> &'static str {
    match origin {
        DeviceOrigin::InternalPs2 => "Internal PS/2",
        DeviceOrigin::ExternalUsb => "External USB",
        DeviceOrigin::ExternalBluetooth => "External Bluetooth",
        DeviceOrigin::HidAmbiguous => "HID (Ambiguous)",
    }
}

fn format_action(action: ActionKind) -> &'static str {
    match action {
        ActionKind::Disable => "Disable",
        ActionKind::Enable => "Enable",
    }
}

fn yes_no(flag: bool) -> &'static str {
    if flag { "Yes" } else { "No" }
}

/// Formats the current device snapshot, aliases, KeyGuard-managed disabled IDs,
/// and action history as a human-readable diagnostic `.txt` report.
pub fn format_export_txt(state: &PersistedState, devices: &[KeyboardDevice]) -> String {
    let mut out = String::new();
    let exported_at = Utc::now().to_rfc3339();

    let _ = writeln!(out, "KeyGuard Diagnostic & Action History Export");
    let _ = writeln!(out, "Exported (UTC): {exported_at}");
    let _ = writeln!(out, "Schema Version: {}", state.schema_version);
    let _ = writeln!(
        out,
        "Preferences: Language={:?}, Theme={:?}",
        state.language, state.theme
    );

    let _ = writeln!(out);
    let _ = writeln!(out, "== Current Keyboard Devices ({}) ==", devices.len());
    if devices.is_empty() {
        let _ = writeln!(out, "  (none)");
    } else {
        for (idx, device) in devices.iter().enumerate() {
            let alias = state.alias_for(&device.instance_id);
            let display = effective_display_name(device, alias, "(Unnamed Keyboard)");
            let managed = state.is_managed_disabled(&device.instance_id);
            let status_label = format_status(device.status);
            let hardware_ids = if device.hardware_ids.is_empty() {
                "None".to_string()
            } else {
                device.hardware_ids.join(", ")
            };

            let _ = writeln!(out, "{}. {display}", idx + 1);
            let _ = writeln!(out, "   Instance ID: {}", device.instance_id);
            let _ = writeln!(out, "   Custom Alias: {}", alias.unwrap_or("None"));
            let _ = writeln!(out, "   Friendly Name: {}", device.friendly_name);
            let _ = writeln!(
                out,
                "   Parent Product: {}",
                device.parent_product_name.as_deref().unwrap_or("None")
            );
            let _ = writeln!(
                out,
                "   Manufacturer: {}",
                device.manufacturer.as_deref().unwrap_or("None")
            );
            let _ = writeln!(
                out,
                "   Enumerator: {}",
                device.enumerator.as_deref().unwrap_or("None")
            );
            let _ = writeln!(
                out,
                "   Status: {status_label} | Present: {} | Problem Code: {}",
                yes_no(device.present),
                device.problem_code
            );
            let _ = writeln!(
                out,
                "   Origin: {} | Critical Input: {} | Managed Disabled by KeyGuard: {}",
                format_origin(device.origin),
                yes_no(device.is_critical_input),
                yes_no(managed)
            );
            let _ = writeln!(out, "   Hardware IDs: {hardware_ids}");
        }
    }

    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "== Managed Disabled IDs ({}) ==",
        state.managed_disabled_ids.len()
    );
    if state.managed_disabled_ids.is_empty() {
        let _ = writeln!(out, "  (none)");
    } else {
        for id in &state.managed_disabled_ids {
            let _ = writeln!(out, "  - {id}");
        }
    }

    let _ = writeln!(out);
    let _ = writeln!(out, "== Custom Aliases ({}) ==", state.aliases.len());
    if state.aliases.is_empty() {
        let _ = writeln!(out, "  (none)");
    } else {
        for (id, alias) in &state.aliases {
            let _ = writeln!(out, "  - {id} => {alias}");
        }
    }

    let _ = writeln!(out);
    let _ = writeln!(out, "== Action History ({}) ==", state.history.len());
    if state.history.is_empty() {
        let _ = writeln!(out, "  (none)");
    } else {
        for entry in &state.history {
            let exit_code = entry
                .exit_code
                .map(|code| code.to_string())
                .unwrap_or_else(|| "N/A".to_string());
            let _ = writeln!(
                out,
                "[{}] {} | {} ({}) | Outcome: {} | Exit Code: {}",
                entry.timestamp_utc,
                format_action(entry.action),
                entry.display_name,
                entry.instance_id,
                entry.outcome,
                exit_code
            );
            let detail = entry.detail.trim();
            if !detail.is_empty() {
                let _ = writeln!(out, "    Detail: {detail}");
            }
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    use crate::model::{DeviceOrigin, DeviceStatus};

    struct TempTestDir {
        path: PathBuf,
    }

    impl TempTestDir {
        fn new(label: &str) -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
            let pid = std::process::id();
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let path = std::env::temp_dir().join(format!(
                "keyguard-storage-test-{label}-{pid}-{nanos}-{seq}"
            ));
            std::fs::create_dir_all(&path).expect("create temp test dir");
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempTestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    fn sample_history(index: usize) -> HistoryEntry {
        HistoryEntry {
            timestamp_utc: format!("2026-12-06T10:{:02}:{:02}Z", (index / 60) % 60, index % 60),
            action: if index % 2 == 0 {
                ActionKind::Disable
            } else {
                ActionKind::Enable
            },
            instance_id: format!(r"ACPI\MSI0007\4&2C29D78A&{index}"),
            display_name: format!("Keyboard #{index}"),
            outcome: "Applied".to_string(),
            exit_code: Some(0),
            detail: format!("entry-{index}"),
        }
    }

    fn sample_device(
        instance_id: &str,
        friendly_name: &str,
        parent_product_name: Option<&str>,
        status: DeviceStatus,
        origin: DeviceOrigin,
        is_critical_input: bool,
    ) -> KeyboardDevice {
        KeyboardDevice {
            instance_id: instance_id.to_string(),
            friendly_name: friendly_name.to_string(),
            parent_product_name: parent_product_name.map(str::to_string),
            manufacturer: Some("Standard keyboards".to_string()),
            enumerator: Some(match origin {
                DeviceOrigin::InternalPs2 => "ACPI".to_string(),
                DeviceOrigin::ExternalUsb => "USB".to_string(),
                DeviceOrigin::ExternalBluetooth => "BTHENUM".to_string(),
                DeviceOrigin::HidAmbiguous => "HID".to_string(),
            }),
            hardware_ids: vec![r"ACPI\VEN_MSI&DEV_0007".to_string()],
            status,
            problem_code: match status {
                DeviceStatus::Disabled => 22,
                DeviceStatus::Problem(code) => code,
                DeviceStatus::Disconnected => 45,
                DeviceStatus::Enabled => 0,
            },
            present: status != DeviceStatus::Disconnected,
            origin,
            is_critical_input,
        }
    }

    #[test]
    fn test_load_missing_file_returns_clean_defaults() {
        let dir = TempTestDir::new("missing");
        let missing_direct = dir.path().join("state.json");
        let report = load_state(&missing_direct);

        assert!(!report.recovered_from_corruption);
        assert_eq!(report.state.schema_version, 1);
        assert_eq!(report.state, PersistedState::default());
        assert!(!dir.path().join("state.json.corrupt.bak").exists());
        assert!(!dir.path().join("state.json.tmp").exists());

        // Also ensure missing parent directories are treated as clean missing state, not corruption.
        let missing_nested = dir.path().join("does-not-exist").join("state.json");
        let nested_report = load_state(&missing_nested);
        assert!(!nested_report.recovered_from_corruption);
        assert_eq!(nested_report.state.schema_version, 1);
        assert_eq!(nested_report.state, PersistedState::default());

        // Verify default state path resolution for both LOCALAPPDATA and temp_dir fallback.
        assert_eq!(
            resolve_state_path(Some(OsStr::new(r"C:\Users\Demo\AppData\Local"))),
            PathBuf::from(r"C:\Users\Demo\AppData\Local")
                .join("KeyGuard")
                .join("state.json")
        );
        assert_eq!(
            resolve_state_path(Some(OsStr::new("   "))),
            std::env::temp_dir().join("KeyGuard").join("state.json")
        );
        assert_eq!(
            resolve_state_path(None),
            std::env::temp_dir().join("KeyGuard").join("state.json")
        );
        assert!(default_state_path().ends_with(Path::new("KeyGuard").join("state.json")));
    }

    #[test]
    fn test_load_corrupt_json_backs_up_and_returns_defaults() {
        let dir = TempTestDir::new("corrupt");
        let state_path = dir.path().join("state.json");
        let backup_path = dir.path().join("state.json.corrupt.bak");

        let corrupt_bytes = b"{broken json";
        std::fs::write(&state_path, corrupt_bytes).expect("write corrupt state.json");

        let report = load_state(&state_path);
        assert!(report.recovered_from_corruption);
        assert_eq!(report.state, PersistedState::default());
        assert_eq!(report.state.schema_version, 1);
        assert!(backup_path.exists());
        assert_eq!(
            std::fs::read(&backup_path).expect("read backup"),
            corrupt_bytes
        );
        assert!(!state_path.exists());

        // Subsequent corruption must cleanly overwrite existing .corrupt.bak (including unsupported schema).
        let invalid_schema = br#"{"schema_version": 99}"#;
        std::fs::write(&state_path, invalid_schema).expect("write invalid schema");
        let second_report = load_state(&state_path);
        assert!(second_report.recovered_from_corruption);
        assert_eq!(second_report.state, PersistedState::default());
        assert_eq!(
            std::fs::read(&backup_path).expect("read overwritten backup"),
            invalid_schema
        );

        // Missing schema_version in `{}` must also be rejected as invalid schema.
        let empty_object = b"{}";
        std::fs::write(&state_path, empty_object).expect("write empty object");
        let third_report = load_state(&state_path);
        assert!(third_report.recovered_from_corruption);
        assert_eq!(third_report.state, PersistedState::default());
        assert_eq!(
            std::fs::read(&backup_path).expect("read empty object backup"),
            empty_object
        );
    }

    #[test]
    fn test_save_state_atomic_creates_parent_and_round_trips() {
        let dir = TempTestDir::new("atomic");
        let nested_state_path = dir
            .path()
            .join("nested")
            .join("KeyGuard")
            .join("state.json");
        let tmp_path = dir
            .path()
            .join("nested")
            .join("KeyGuard")
            .join("state.json.tmp");

        let mut state = PersistedState {
            language: LocalePref::Id,
            theme: ThemePref::Dark,
            ..PersistedState::default()
        };
        state.set_alias(r"acpi\msi0007\4&2c29d78a&0", "Laptop Internal");
        state.set_alias(r"HID\VID_3434&PID_0221\7&1234", "Keychron Desk");
        state.mark_disabled(r"acpi\msi0007\4&2c29d78a&0");
        state.push_history(sample_history(0));
        state.push_history(sample_history(1));

        save_state_atomic(&nested_state_path, &state).expect("save nested state");
        assert!(nested_state_path.exists());
        assert!(!tmp_path.exists());

        let reloaded = load_state(&nested_state_path);
        assert!(!reloaded.recovered_from_corruption);
        assert_eq!(reloaded.state, state);

        // Saving again over an existing file must atomically replace it without leaving .tmp.
        state.language = LocalePref::En;
        state.theme = ThemePref::Light;
        state.mark_enabled(r"ACPI\MSI0007\4&2C29D78A&0");
        state.set_alias(r"ACPI\MSI0007\4&2C29D78A&0", "   ");

        save_state_atomic(&nested_state_path, &state).expect("overwrite existing state");
        assert!(nested_state_path.exists());
        assert!(!tmp_path.exists());

        let reloaded_second = load_state(&nested_state_path);
        assert!(!reloaded_second.recovered_from_corruption);
        assert_eq!(reloaded_second.state, state);
    }

    #[test]
    fn test_aliases_and_managed_ids_are_case_normalized_and_history_capped() {
        let mut state = PersistedState::default();

        state.set_alias(
            r" acpi\msi0007\4&2c29d78a&0 ",
            "  Built-in Laptop Keyboard \t ",
        );
        assert_eq!(
            state.alias_for(r"acpi\msi0007\4&2c29d78a&0"),
            Some("Built-in Laptop Keyboard")
        );
        assert_eq!(
            state.alias_for(r"ACPI\MSI0007\4&2C29D78A&0"),
            Some("Built-in Laptop Keyboard")
        );
        assert!(state.aliases.contains_key(r"ACPI\MSI0007\4&2C29D78A&0"));
        assert_eq!(state.aliases.len(), 1);

        // Whitespace-only alias removes the entry.
        state.set_alias(r"ACPI\MSI0007\4&2C29D78A&0", "   \r\n  ");
        assert_eq!(state.alias_for(r"acpi\msi0007\4&2c29d78a&0"), None);
        assert!(state.aliases.is_empty());

        // Managed disabled IDs are normalized to uppercase across mark/check/unmark.
        state.mark_disabled(r" hid\vid_3554&pid_f567\7&21015942&0&0000 ");
        assert!(state.is_managed_disabled(r"HID\VID_3554&PID_F567\7&21015942&0&0000"));
        assert!(state.is_managed_disabled(r"hid\vid_3554&pid_f567\7&21015942&0&0000"));
        assert!(
            state
                .managed_disabled_ids
                .contains(r"HID\VID_3554&PID_F567\7&21015942&0&0000")
        );

        state.mark_enabled(r"hid\vid_3554&pid_f567\7&21015942&0&0000");
        assert!(!state.is_managed_disabled(r"HID\VID_3554&PID_F567\7&21015942&0&0000"));
        assert!(state.managed_disabled_ids.is_empty());

        // Pushing 205 entries retains exactly the newest 200 (entries 5..=204).
        for idx in 0..205 {
            state.push_history(sample_history(idx));
        }
        assert_eq!(state.history.len(), MAX_HISTORY_ENTRIES);
        assert_eq!(state.history.first().unwrap().detail, "entry-5");
        assert_eq!(state.history.last().unwrap().detail, "entry-204");
    }

    #[test]
    fn test_format_export_json_and_txt_contain_devices_and_history() {
        let mut state = PersistedState {
            language: LocalePref::En,
            theme: ThemePref::Dark,
            ..PersistedState::default()
        };
        let internal_id = r"ACPI\MSI0007\4&2C29D78A&0";
        let external_id = r"HID\VID_3434&PID_0221\7&1234&0&0000";

        state.set_alias(internal_id, "Broken Laptop Deck");
        state.mark_disabled(internal_id);
        state.push_history(HistoryEntry {
            timestamp_utc: "2026-12-06T12:34:56Z".to_string(),
            action: ActionKind::Disable,
            instance_id: internal_id.to_string(),
            display_name: "Broken Laptop Deck".to_string(),
            outcome: "RebootRequired".to_string(),
            exit_code: Some(3010),
            detail: "pnputil /disable-device /force succeeded; reboot required".to_string(),
        });

        let devices = vec![
            sample_device(
                internal_id,
                "Standard PS/2 Keyboard",
                None,
                DeviceStatus::Disabled,
                DeviceOrigin::InternalPs2,
                true,
            ),
            sample_device(
                external_id,
                "HID Keyboard Device",
                Some("Keychron K2 Pro"),
                DeviceStatus::Enabled,
                DeviceOrigin::ExternalUsb,
                false,
            ),
        ];

        let json_str = format_export_json(&state, &devices).expect("format export JSON");
        let parsed: serde_json::Value =
            serde_json::from_str(&json_str).expect("export JSON must parse cleanly");

        let exported_at = parsed["exported_at_utc"]
            .as_str()
            .expect("exported_at_utc string");
        chrono::DateTime::parse_from_rfc3339(exported_at)
            .expect("exported_at_utc must be valid RFC3339");
        assert_eq!(parsed["schema_version"], 1);
        assert_eq!(parsed["devices"].as_array().unwrap().len(), 2);
        assert_eq!(parsed["devices"][0]["instance_id"], internal_id);
        assert_eq!(parsed["devices"][1]["instance_id"], external_id);
        assert_eq!(parsed["aliases"][internal_id], "Broken Laptop Deck");
        assert_eq!(parsed["managed_disabled_ids"][0], internal_id);
        assert_eq!(parsed["history"].as_array().unwrap().len(), 1);
        assert_eq!(parsed["history"][0]["timestamp_utc"], "2026-12-06T12:34:56Z");
        assert_eq!(parsed["history"][0]["outcome"], "RebootRequired");

        let txt = format_export_txt(&state, &devices);
        assert!(txt.contains("Exported (UTC):"));
        assert!(txt.contains(internal_id));
        assert!(txt.contains(external_id));
        assert!(txt.contains("Broken Laptop Deck"));
        assert!(txt.contains("Keychron K2 Pro"));
        assert!(txt.contains("2026-12-06T12:34:56Z"));
        assert!(txt.contains("RebootRequired"));
        assert!(txt.contains("3010"));
        assert!(txt.contains("pnputil /disable-device /force succeeded; reboot required"));
    }

    #[test]
    fn test_load_state_normalizes_hand_edited_json_and_caps_history() {
        let dir = TempTestDir::new("normalize");
        let state_path = dir.path().join("state.json");

        let history_entries: Vec<HistoryEntry> = (0..205).map(sample_history).collect();
        let raw_json = serde_json::json!({
            "schema_version": 1,
            "language": "Id",
            "theme": "Dark",
            "aliases": {
                " acpi\\msi0007\\4&2c29d78a&0 ": "  Desk Laptop  ",
                "hid\\vid_1234&pid_5678\\1": "Lowercase Loser",
                "HID\\VID_1234&PID_5678\\1": "  Canonical Winner  ",
                " hid\\vid_2222&pid_3333\\2 ": "Padded Loser",
                "HID\\VID_2222&PID_3333\\2": "Canonical Winner 2",
                "HID\\VID_9999&PID_0001\\3": "   \t ",
                "   ": "Dropped Empty Key"
            },
            "managed_disabled_ids": [
                " acpi\\msi0007\\4&2c29d78a&0 ",
                "ACPI\\MSI0007\\4&2C29D78A&0",
                "  ",
                "hid\\vid_1234&pid_5678\\1"
            ],
            "history": history_entries
        });

        std::fs::write(
            &state_path,
            serde_json::to_vec_pretty(&raw_json).expect("serialize raw hand-edited json"),
        )
        .expect("write hand-edited state.json");

        let mut report = load_state(&state_path);
        assert!(!report.recovered_from_corruption);
        assert_eq!(report.state.language, LocalePref::Id);
        assert_eq!(report.state.theme, ThemePref::Dark);

        assert_eq!(
            report.state.alias_for(r"ACPI\MSI0007\4&2C29D78A&0"),
            Some("Desk Laptop")
        );
        assert_eq!(
            report.state.alias_for(r"acpi\msi0007\4&2c29d78a&0"),
            Some("Desk Laptop")
        );
        assert_eq!(
            report.state.alias_for(r"hid\vid_1234&pid_5678\1"),
            Some("Canonical Winner")
        );
        assert_eq!(
            report.state.alias_for(r"hid\vid_2222&pid_3333\2"),
            Some("Canonical Winner 2")
        );
        assert_eq!(report.state.alias_for(r"HID\VID_9999&PID_0001\3"), None);
        assert_eq!(report.state.aliases.len(), 3);
        assert!(
            report
                .state
                .aliases
                .keys()
                .all(|key| key == &normalize_instance_id(key))
        );

        assert!(report.state.is_managed_disabled(r"ACPI\MSI0007\4&2C29D78A&0"));
        assert!(report.state.is_managed_disabled(r"acpi\msi0007\4&2c29d78a&0"));
        assert!(report.state.is_managed_disabled(r"HID\VID_1234&PID_5678\1"));
        assert_eq!(report.state.managed_disabled_ids.len(), 2);

        report.state.mark_enabled(r"acpi\msi0007\4&2c29d78a&0");
        assert!(!report.state.is_managed_disabled(r"ACPI\MSI0007\4&2C29D78A&0"));
        assert_eq!(report.state.managed_disabled_ids.len(), 1);

        assert_eq!(report.state.history.len(), MAX_HISTORY_ENTRIES);
        assert_eq!(report.state.history.first().unwrap().detail, "entry-5");
        assert_eq!(report.state.history.last().unwrap().detail, "entry-204");
    }

    #[test]
    fn test_save_state_atomic_cleans_up_tmp_when_replace_fails() {
        let dir = TempTestDir::new("replace-fail");
        let target_as_dir = dir.path().join("state.json");
        let tmp_path = dir.path().join("state.json.tmp");
        std::fs::create_dir_all(&target_as_dir).expect("create directory at target path");

        let result = save_state_atomic(&target_as_dir, &PersistedState::default());
        assert!(result.is_err());
        assert!(!tmp_path.exists());
        assert!(target_as_dir.is_dir());
    }

    #[test]
    fn test_load_state_recovers_from_unreadable_path_and_supports_utf8_bom() {
        // Non-NotFound read error (existing directory at state.json) returns clean defaults
        // with recovered_from_corruption = true and never panics.
        let dir = TempTestDir::new("unreadable-and-bom");
        let dir_as_state = dir.path().join("state.json");
        std::fs::create_dir_all(&dir_as_state).expect("create directory at state path");

        let unreadable_report = load_state(&dir_as_state);
        assert!(unreadable_report.recovered_from_corruption);
        assert_eq!(unreadable_report.state, PersistedState::default());

        // UTF-8 BOM-prefixed valid JSON loads cleanly without corruption recovery.
        let bom_dir = TempTestDir::new("utf8-bom");
        let bom_state_path = bom_dir.path().join("state.json");
        let mut expected = PersistedState {
            language: LocalePref::Id,
            theme: ThemePref::Light,
            ..PersistedState::default()
        };
        expected.set_alias(r"acpi\msi0007\4&2c29d78a&0", "BOM Keyboard");
        expected.mark_disabled(r"acpi\msi0007\4&2c29d78a&0");
        expected.push_history(sample_history(42));

        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(&serde_json::to_vec_pretty(&expected).expect("serialize state"));
        std::fs::write(&bom_state_path, &bytes).expect("write BOM-prefixed state.json");

        let bom_report = load_state(&bom_state_path);
        assert!(!bom_report.recovered_from_corruption);
        assert_eq!(bom_report.state, expected);
        assert!(!bom_dir.path().join("state.json.corrupt.bak").exists());
    }
}
