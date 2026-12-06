//! Hidden `pnputil.exe` executor, OS capability detection, and Windows system helpers.
//!
//! All executables (`pnputil.exe`, `osk.exe`, `shutdown.exe`) are resolved directly
//! under `%SystemRoot%\System32` (falling back to `C:\Windows\System32`) — never via
//! `cmd.exe`, `powershell.exe`, or temporary script files.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use crate::model::{ActionKind, ActionOutcome, OsCapabilities};

/// Process exit code indicating `pnputil.exe` completed immediately without reboot.
pub const EXIT_SUCCESS: i32 = 0;

/// Windows `ERROR_SUCCESS_REBOOT_REQUIRED` (`3010`): action succeeded and takes effect after reboot.
pub const EXIT_REBOOT_REQUIRED: i32 = 3010;

/// Win32 process creation flag `CREATE_NO_WINDOW` (`0x0800_0000`).
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// ASCII `/force` switch searched case-insensitively in `pnputil` help output.
const FORCE_FLAG: &[u8] = b"/force";

/// Top-level `pnputil.exe` command verbs used to isolate `/disable-device` help
/// from sibling commands (notably `/delete-driver`, which already accepted `/force`
/// on Windows 10 before `/disable-device /force` existed).
const PNPUTIL_COMMAND_HEADERS: &[&str] = &[
    "/add-driver",
    "/delete-driver",
    "/export-driver",
    "/enum-drivers",
    "/enum-devices",
    "/enum-devicetree",
    "/disable-device",
    "/enable-device",
    "/restart-device",
    "/remove-device",
    "/scan-devices",
    "/enum-classes",
    "/enum-interfaces",
    "/enum-containers",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CommandSection {
    DisableDevice,
    OtherCommand,
    HelpTerminator,
}

fn is_flag_boundary(ch: Option<char>) -> bool {
    match ch {
        None => true,
        Some(c) => !c.is_alphanumeric() && !matches!(c, '_' | '-' | '/' | '\\'),
    }
}

fn contains_force_flag(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() < FORCE_FLAG.len() {
        return false;
    }

    for idx in 0..=bytes.len() - FORCE_FLAG.len() {
        if bytes[idx..idx + FORCE_FLAG.len()].eq_ignore_ascii_case(FORCE_FLAG) {
            // SAFETY (UTF-8 boundaries): Every matched byte in `/force` is ASCII (< 0x80),
            // so `idx` and `idx + FORCE_FLAG.len()` are guaranteed UTF-8 char boundaries.
            let prev = text[..idx].chars().next_back();
            let next = text[idx + FORCE_FLAG.len()..].chars().next();
            if is_flag_boundary(prev) && is_flag_boundary(next) {
                return true;
            }
        }
    }

    false
}

fn classify_command_header(line: &str) -> Option<CommandSection> {
    let trimmed = line.trim();
    if trimmed.is_empty()
        || trimmed.contains("<...>")
        || trimmed.contains("<…>")
        || trimmed.ends_with('|')
    {
        return None;
    }

    if trimmed.eq_ignore_ascii_case("/?")
        || (trimmed.len() > 2
            && trimmed.as_bytes()[..2].eq_ignore_ascii_case(b"/?")
            && trimmed[2..].starts_with(char::is_whitespace))
    {
        return Some(CommandSection::HelpTerminator);
    }

    for &cmd in PNPUTIL_COMMAND_HEADERS {
        if trimmed.len() >= cmd.len()
            && trimmed.as_bytes()[..cmd.len()].eq_ignore_ascii_case(cmd.as_bytes())
        {
            let rest = &trimmed[cmd.len()..];
            if rest.is_empty() || rest.starts_with(char::is_whitespace) {
                return Some(if cmd == "/disable-device" {
                    CommandSection::DisableDevice
                } else {
                    CommandSection::OtherCommand
                });
            }
        }
    }

    None
}

/// Checks whether `pnputil` help output advertises `/force` for `/disable-device`.
///
/// Matching is ASCII case-insensitive with token-boundary checks so `/force`,
/// `/FORCE`, `[/force]`, and localized surrounding text match while `/forced`,
/// `/forceful`, and `foo/force` do not. When full multi-command `pnputil /?`
/// output is provided, only the `/disable-device` section is inspected so
/// `/delete-driver /force` on Windows 10 never causes a false positive.
pub fn parse_pnputil_force_support(help_output: &str) -> bool {
    let mut saw_any_command_header = false;
    let mut in_disable_device_section = false;
    let mut disable_section_has_force = false;

    for line in help_output.lines() {
        match classify_command_header(line) {
            Some(CommandSection::DisableDevice) => {
                saw_any_command_header = true;
                in_disable_device_section = true;
                if contains_force_flag(line) {
                    disable_section_has_force = true;
                }
            }
            Some(CommandSection::OtherCommand) => {
                saw_any_command_header = true;
                in_disable_device_section = false;
            }
            Some(CommandSection::HelpTerminator) => {
                in_disable_device_section = false;
            }
            None => {
                if in_disable_device_section && contains_force_flag(line) {
                    disable_section_has_force = true;
                }
            }
        }
    }

    if saw_any_command_header {
        disable_section_has_force
    } else {
        contains_force_flag(help_output)
    }
}

/// Builds the exact argv slice passed directly to `pnputil.exe`.
///
/// `ActionKind::Enable` always ignores `use_force`.
pub fn build_pnputil_args(action: ActionKind, instance_id: &str, use_force: bool) -> Vec<String> {
    match action {
        ActionKind::Disable if use_force => vec![
            "/disable-device".to_string(),
            instance_id.to_string(),
            "/force".to_string(),
        ],
        ActionKind::Disable => vec!["/disable-device".to_string(), instance_id.to_string()],
        ActionKind::Enable => vec!["/enable-device".to_string(), instance_id.to_string()],
    }
}

/// Maps a numeric `pnputil.exe` exit code into an [`ActionOutcome`] without ever
/// parsing localized stdout/stderr text.
///
/// - `0` (`EXIT_SUCCESS`) → [`ActionOutcome::Applied`]
/// - `3010` (`EXIT_REBOOT_REQUIRED`) → [`ActionOutcome::RebootRequired`]
/// - Any other exit code:
///   - `ActionKind::Disable && is_critical_input && !supports_force` → [`ActionOutcome::NeedsWin11Force`]
///   - Otherwise → [`ActionOutcome::Failed`]
pub fn classify_pnputil_exit(
    action: ActionKind,
    is_critical_input: bool,
    supports_force: bool,
    exit_code: i32,
    output: String,
) -> ActionOutcome {
    match exit_code {
        EXIT_SUCCESS => ActionOutcome::Applied,
        EXIT_REBOOT_REQUIRED => ActionOutcome::RebootRequired,
        _ if action == ActionKind::Disable && is_critical_input && !supports_force => {
            ActionOutcome::NeedsWin11Force { exit_code, output }
        }
        _ => ActionOutcome::Failed { exit_code, output },
    }
}

/// Resolves `%SystemRoot%\System32\<binary_name>`, falling back to `C:\Windows\System32\<binary_name>`.
pub(crate) fn resolve_system32_binary(system_root: Option<&OsStr>, binary_name: &str) -> PathBuf {
    let root = system_root
        .filter(|value| !value.is_empty() && !value.to_string_lossy().trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));

    root.join("System32").join(binary_name)
}

fn pnputil_path() -> PathBuf {
    resolve_system32_binary(std::env::var_os("SystemRoot").as_deref(), "pnputil.exe")
}

fn osk_path() -> PathBuf {
    resolve_system32_binary(std::env::var_os("SystemRoot").as_deref(), "osk.exe")
}

fn shutdown_path() -> PathBuf {
    resolve_system32_binary(std::env::var_os("SystemRoot").as_deref(), "shutdown.exe")
}

#[cfg(windows)]
fn apply_hidden_window(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn apply_hidden_window(_cmd: &mut Command) {}

/// Combines stdout and stderr lossily into a clean diagnostic string.
pub(crate) fn combine_command_output(stdout: &[u8], stderr: &[u8]) -> String {
    let out = String::from_utf8_lossy(stdout);
    let err = String::from_utf8_lossy(stderr);
    let out_trimmed = out.trim();
    let err_trimmed = err.trim();

    match (out_trimmed.is_empty(), err_trimmed.is_empty()) {
        (true, true) => String::new(),
        (false, true) => out_trimmed.to_string(),
        (true, false) => err_trimmed.to_string(),
        (false, false) => format!("{out_trimmed}\n{err_trimmed}"),
    }
}

/// Parses registry version values and `pnputil /?` output into [`OsCapabilities`].
pub(crate) fn assemble_os_capabilities(
    major: Option<u32>,
    minor: Option<u32>,
    build_str: Option<&str>,
    help_output: Option<&str>,
) -> OsCapabilities {
    let build = build_str
        .and_then(|raw| raw.trim_end_matches('\0').trim().parse::<u32>().ok())
        .unwrap_or(0);

    OsCapabilities {
        major: major.unwrap_or(0),
        minor: minor.unwrap_or(0),
        build,
        supports_pnputil_force: help_output.is_some_and(parse_pnputil_force_support),
    }
}

#[cfg(windows)]
fn to_wide_null(value: &OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    value.encode_wide().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn read_hklm_dword(subkey: &[u16], value_name: &[u16]) -> Option<u32> {
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::ptr::null_mut;

    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW,
    };

    let mut data: u32 = 0;
    let mut data_size: u32 = size_of::<u32>() as u32;

    // SAFETY: `subkey` and `value_name` are NUL-terminated UTF-16 slices; `data`
    // points to a writable `u32` whose byte size is passed in `data_size`.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            subkey.as_ptr(),
            value_name.as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&mut data as *mut u32).cast::<c_void>(),
            &mut data_size,
        )
    };

    if status == ERROR_SUCCESS && data_size == size_of::<u32>() as u32 {
        Some(data)
    } else {
        None
    }
}

#[cfg(windows)]
fn read_hklm_string(subkey: &[u16], value_name: &[u16]) -> Option<String> {
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::ptr::null_mut;

    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};

    let mut data_size: u32 = 0;

    // SAFETY: `subkey` and `value_name` are NUL-terminated UTF-16 slices; passing
    // a null buffer queries the required byte length into `data_size`.
    let query_status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            subkey.as_ptr(),
            value_name.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            null_mut(),
            &mut data_size,
        )
    };

    if query_status != ERROR_SUCCESS || data_size == 0 {
        return None;
    }

    let mut buf = vec![0u16; (data_size as usize).div_ceil(size_of::<u16>())];
    let mut buf_bytes = u32::try_from(buf.len().checked_mul(size_of::<u16>())?).ok()?;

    // SAFETY: `buf` is allocated with at least `buf_bytes` writable bytes; `subkey`
    // and `value_name` are NUL-terminated UTF-16 slices.
    let read_status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            subkey.as_ptr(),
            value_name.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            buf.as_mut_ptr().cast::<c_void>(),
            &mut buf_bytes,
        )
    };

    if read_status != ERROR_SUCCESS {
        return None;
    }

    let u16_len = (buf_bytes as usize / size_of::<u16>()).min(buf.len());
    let slice = &buf[..u16_len];
    let end = slice.iter().position(|&unit| unit == 0).unwrap_or(slice.len());
    Some(String::from_utf16_lossy(&slice[..end]))
}

#[cfg(windows)]
fn probe_pnputil_help() -> Option<String> {
    let mut cmd = Command::new(pnputil_path());
    cmd.arg("/?").stdin(Stdio::null());
    apply_hidden_window(&mut cmd);

    let output = cmd.output().ok()?;
    Some(combine_command_output(&output.stdout, &output.stderr))
}

/// Probes Windows version from `HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion`
/// and runs read-only `pnputil.exe /?` hidden once to determine `/force` support.
#[cfg(windows)]
pub fn detect_os_capabilities() -> OsCapabilities {
    let subkey = to_wide_null(OsStr::new(
        r"SOFTWARE\Microsoft\Windows NT\CurrentVersion",
    ));
    let major_name = to_wide_null(OsStr::new("CurrentMajorVersionNumber"));
    let minor_name = to_wide_null(OsStr::new("CurrentMinorVersionNumber"));
    let build_name = to_wide_null(OsStr::new("CurrentBuildNumber"));

    let major = read_hklm_dword(&subkey, &major_name);
    let minor = read_hklm_dword(&subkey, &minor_name);
    let build_str = read_hklm_string(&subkey, &build_name);
    let help_output = probe_pnputil_help();

    assemble_os_capabilities(major, minor, build_str.as_deref(), help_output.as_deref())
}

#[cfg(not(windows))]
pub fn detect_os_capabilities() -> OsCapabilities {
    OsCapabilities {
        major: 0,
        minor: 0,
        build: 0,
        supports_pnputil_force: false,
    }
}

/// Executes `pnputil.exe` hidden (with `CREATE_NO_WINDOW`) to enable or disable a device.
///
/// On Windows 10 / pre-22H2 builds (`!supports_force`), disabling a critical input device
/// attempts `/disable-device <id>` without `/force` first ("try first, then explain") and
/// returns [`ActionOutcome::NeedsWin11Force`] only if that exits non-zero (and not `3010`).
pub fn run_pnputil_action(
    action: ActionKind,
    instance_id: &str,
    is_critical_input: bool,
    supports_force: bool,
) -> ActionOutcome {
    let trimmed_id = instance_id.trim();
    if trimmed_id.is_empty() {
        return ActionOutcome::Failed {
            exit_code: -1,
            output: "Device instance ID is empty".to_string(),
        };
    }

    let use_force = matches!(action, ActionKind::Disable) && is_critical_input && supports_force;
    let args = build_pnputil_args(action, trimmed_id, use_force);

    let mut cmd = Command::new(pnputil_path());
    cmd.args(&args).stdin(Stdio::null());
    apply_hidden_window(&mut cmd);

    match cmd.output() {
        Ok(out) => {
            let exit_code = out.status.code().unwrap_or(-1);
            let combined = combine_command_output(&out.stdout, &out.stderr);
            classify_pnputil_exit(
                action,
                is_critical_input,
                supports_force,
                exit_code,
                combined,
            )
        }
        Err(err) => ActionOutcome::Failed {
            exit_code: -1,
            output: err.to_string(),
        },
    }
}

/// Launches the Windows On-Screen Keyboard (`%SystemRoot%\System32\osk.exe`) detached.
///
/// Uses `ShellExecuteW` with `"open"` so `osk.exe`'s `uiAccess="true"` manifest is
/// handled cleanly under UAC/UIPI, falling back to direct `Command::spawn` if needed.
#[cfg(windows)]
pub fn launch_osk() -> Result<(), String> {
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let path = osk_path();
    let verb = to_wide_null(OsStr::new("open"));
    let file = to_wide_null(path.as_os_str());

    // SAFETY: `verb` and `file` are NUL-terminated UTF-16 strings; null pointers
    // are valid for optional `hwnd`, `lpParameters`, and `lpDirectory`.
    let result = unsafe {
        ShellExecuteW(
            null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    };

    let code = result as isize;
    if code > 32 {
        return Ok(());
    }

    Command::new(&path)
        .stdin(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|err| {
            format!(
                "Failed to launch {} (ShellExecuteW code {code}; spawn error: {err})",
                path.display()
            )
        })
}

#[cfg(not(windows))]
pub fn launch_osk() -> Result<(), String> {
    Err("Windows On-Screen Keyboard (osk.exe) is only available on Windows".to_string())
}

/// Triggers an immediate Windows restart via `%SystemRoot%\System32\shutdown.exe /r /t 0`.
///
/// Must only be invoked after an explicit user confirmation dialog.
pub fn trigger_windows_restart() -> Result<(), String> {
    let path = shutdown_path();
    let mut cmd = Command::new(&path);
    cmd.args(["/r", "/t", "0"]).stdin(Stdio::null());
    apply_hidden_window(&mut cmd);

    let output = cmd
        .output()
        .map_err(|err| format!("Failed to launch {}: {err}", path.display()))?;

    if output.status.success() {
        Ok(())
    } else {
        let code = output.status.code().unwrap_or(-1);
        let detail = combine_command_output(&output.stdout, &output.stderr);
        if detail.is_empty() {
            Err(format!("shutdown.exe exited with code {code}"))
        } else {
            Err(format!("shutdown.exe exited with code {code}: {detail}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_WIN11_FULL_HELP: &str = r#"PNPUTIL [/add-driver <...> | /delete-driver <...> |
         /disable-device <...> | /enable-device <...> | /?]

Commands:

  /delete-driver <oem#.inf> [/uninstall] [/force] [/reboot]
    Delete driver package from the driver store.
      /force - delete driver package even when it is in use by devices.

  /disable-device [<instance ID> | /deviceid <device ID>] [/class <name | GUID>]
                  [/reboot] [/force]
    Disable devices on the system.
      /reboot - reboot system if needed to complete the operation.
      /force - disable even if device provides critical system functionality.

  /enable-device [<instance ID> | /deviceid <device ID>] [/reboot]
    Enable devices on the system.
"#;

    const SAMPLE_WIN10_FULL_HELP: &str = r#"PNPUTIL [/add-driver <...> | /delete-driver <...> |
         /disable-device <...> | /enable-device <...> | /?]

Commands:

  /delete-driver <oem#.inf> [/uninstall] [/force] [/reboot]
    Delete driver package from the driver store.
      /force - delete driver package even when it is in use by devices.

  /disable-device <instance ID> [/reboot]
    Disable device on the system.
      /reboot - reboot system if needed to complete the operation.

  /enable-device <instance ID> [/reboot]
    Enable device on the system.

  /remove-device <instance ID> [/subtree] [/reboot] [/force]
    Attempt to remove a device from the system.
      /force - remove even if device provides critical system functionality.
"#;

    const SAMPLE_WIN10_LEGACY_HELP_NO_DISABLE: &str = r#"PNPUTIL [/add-driver <...> | /delete-driver <...> | /?]

Commands:

  /delete-driver <oem#.inf> [/uninstall] [/force] [/reboot]
    Delete driver package from the driver store.
      /force - delete driver package even when it is in use by devices.
"#;

    #[test]
    fn test_parse_pnputil_force_support_case_insensitive_and_boundary() {
        // Standalone / case-insensitive / bracketed / whitespace-bounded forms
        assert!(parse_pnputil_force_support("/force"));
        assert!(parse_pnputil_force_support("/FORCE"));
        assert!(parse_pnputil_force_support("/FoRcE"));
        assert!(parse_pnputil_force_support("[/force]"));
        assert!(parse_pnputil_force_support("  /force  "));
        assert!(parse_pnputil_force_support("(/FORCE)"));
        assert!(parse_pnputil_force_support(
            "Menonaktifkan perangkat kritis dengan [/force] pada Windows 11"
        ));
        assert!(parse_pnputil_force_support(
            "Gerät mit /FORCE erzwingen (日本語テキスト[/force]テスト)"
        ));
        // Later valid token still matches after an earlier rejected token
        assert!(parse_pnputil_force_support(
            "Option /forced ignored, use [/force] instead"
        ));
        // Full Windows 11 `pnputil /?` help output
        assert!(parse_pnputil_force_support(SAMPLE_WIN11_FULL_HELP));

        // Rejected boundary / missing / Windows 10 false-positive cases
        assert!(!parse_pnputil_force_support(""));
        assert!(!parse_pnputil_force_support("/forced"));
        assert!(!parse_pnputil_force_support("/forceful"));
        assert!(!parse_pnputil_force_support("foo/force"));
        assert!(!parse_pnputil_force_support("/force-all"));
        assert!(!parse_pnputil_force_support("/force_mode"));
        assert!(!parse_pnputil_force_support("//force"));
        assert!(!parse_pnputil_force_support(r"C:\tools\force /reboot"));
        assert!(!parse_pnputil_force_support(
            "  /disable-device <instance ID> [/reboot]"
        ));
        // Windows 10 `pnputil /?` has `/force` under `/delete-driver`, NOT `/disable-device`!
        assert!(!parse_pnputil_force_support(SAMPLE_WIN10_FULL_HELP));
        // Older Windows 10 `pnputil /?` has `/delete-driver /force` and no `/disable-device`
        assert!(!parse_pnputil_force_support(
            SAMPLE_WIN10_LEGACY_HELP_NO_DISABLE
        ));
    }

    #[test]
    fn test_build_pnputil_args_disable_enable_and_force() {
        let id = r"ACPI\MSI0007\4&2C29D78A&0";

        assert_eq!(
            build_pnputil_args(ActionKind::Disable, id, true),
            vec!["/disable-device", id, "/force"]
        );
        assert_eq!(
            build_pnputil_args(ActionKind::Disable, id, false),
            vec!["/disable-device", id]
        );
        assert_eq!(
            build_pnputil_args(ActionKind::Enable, id, true),
            vec!["/enable-device", id]
        );
        assert_eq!(
            build_pnputil_args(ActionKind::Enable, id, false),
            vec!["/enable-device", id]
        );
    }

    #[test]
    fn test_classify_pnputil_exit_zero_and_3010() {
        // Exit 0 -> Applied and 3010 -> RebootRequired regardless of localized stdout text
        for action in [ActionKind::Disable, ActionKind::Enable] {
            for is_critical in [false, true] {
                for supports_force in [false, true] {
                    assert_eq!(
                        classify_pnputil_exit(
                            action,
                            is_critical,
                            supports_force,
                            EXIT_SUCCESS,
                            "Gagal / Fehler / エラー".to_string(),
                        ),
                        ActionOutcome::Applied
                    );
                    assert_eq!(
                        classify_pnputil_exit(
                            action,
                            is_critical,
                            supports_force,
                            EXIT_REBOOT_REQUIRED,
                            "Perlu mulai ulang / Neustart erforderlich".to_string(),
                        ),
                        ActionOutcome::RebootRequired
                    );
                }
            }
        }
    }

    #[test]
    fn test_non_force_os_critical_failure_maps_to_needs_win11_force_ignoring_localized_stdout() {
        let localized = "Akses ditolak / Fehler".to_string();

        assert_eq!(
            classify_pnputil_exit(ActionKind::Disable, true, false, 5, localized.clone()),
            ActionOutcome::NeedsWin11Force {
                exit_code: 5,
                output: localized.clone(),
            }
        );
        assert_eq!(
            classify_pnputil_exit(ActionKind::Disable, true, false, 50, localized.clone()),
            ActionOutcome::NeedsWin11Force {
                exit_code: 50,
                output: localized.clone(),
            }
        );

        // Same error on a non-critical USB device is a regular Failed outcome
        assert_eq!(
            classify_pnputil_exit(ActionKind::Disable, false, false, 5, localized.clone()),
            ActionOutcome::Failed {
                exit_code: 5,
                output: localized.clone(),
            }
        );

        // Critical device on a `/force`-capable OS that still failed is Failed, not NeedsWin11Force
        assert_eq!(
            classify_pnputil_exit(ActionKind::Disable, true, true, 5, localized.clone()),
            ActionOutcome::Failed {
                exit_code: 5,
                output: localized.clone(),
            }
        );

        // Re-enabling never requires Windows 11 `/force`
        assert_eq!(
            classify_pnputil_exit(ActionKind::Enable, true, false, 5, localized.clone()),
            ActionOutcome::Failed {
                exit_code: 5,
                output: localized,
            }
        );
    }

    #[test]
    fn test_non_force_os_critical_success_still_applies() {
        assert_eq!(
            classify_pnputil_exit(
                ActionKind::Disable,
                true,
                false,
                EXIT_SUCCESS,
                "Perangkat dinonaktifkan.".to_string(),
            ),
            ActionOutcome::Applied
        );
        assert_eq!(
            classify_pnputil_exit(
                ActionKind::Disable,
                true,
                false,
                EXIT_REBOOT_REQUIRED,
                "Mulai ulang diperlukan.".to_string(),
            ),
            ActionOutcome::RebootRequired
        );
    }

    #[test]
    fn test_resolve_system32_binary_uses_system_root_with_fallback() {
        assert_eq!(
            resolve_system32_binary(Some(OsStr::new(r"D:\Windows")), "pnputil.exe"),
            PathBuf::from(r"D:\Windows\System32\pnputil.exe")
        );
        assert_eq!(
            resolve_system32_binary(None, "pnputil.exe"),
            PathBuf::from(r"C:\Windows\System32\pnputil.exe")
        );
        assert_eq!(
            resolve_system32_binary(Some(OsStr::new("")), "osk.exe"),
            PathBuf::from(r"C:\Windows\System32\osk.exe")
        );
        assert_eq!(
            resolve_system32_binary(Some(OsStr::new("   ")), "shutdown.exe"),
            PathBuf::from(r"C:\Windows\System32\shutdown.exe")
        );
    }

    #[test]
    fn test_assemble_os_capabilities_parses_registry_version_and_force_flag() {
        assert_eq!(
            assemble_os_capabilities(
                Some(10),
                Some(0),
                Some("26300\0"),
                Some(SAMPLE_WIN11_FULL_HELP),
            ),
            OsCapabilities {
                major: 10,
                minor: 0,
                build: 26300,
                supports_pnputil_force: true,
            }
        );
        assert_eq!(
            assemble_os_capabilities(
                Some(10),
                Some(0),
                Some(" 19045 "),
                Some(SAMPLE_WIN10_FULL_HELP),
            ),
            OsCapabilities {
                major: 10,
                minor: 0,
                build: 19045,
                supports_pnputil_force: false,
            }
        );
        assert_eq!(
            assemble_os_capabilities(None, None, Some("not-a-build"), None),
            OsCapabilities {
                major: 0,
                minor: 0,
                build: 0,
                supports_pnputil_force: false,
            }
        );
    }

    #[test]
    fn test_combine_command_output_merges_stdout_and_stderr() {
        assert_eq!(combine_command_output(b"  OK\r\n", b""), "OK");
        assert_eq!(
            combine_command_output(b"", b"Access denied\r\n"),
            "Access denied"
        );
        assert_eq!(
            combine_command_output(b"Line 1\r\n", b"Line 2\r\n"),
            "Line 1\nLine 2"
        );
        assert_eq!(combine_command_output(b"   \r\n", b"\t"), "");
        assert_eq!(
            combine_command_output(&[0xFF, b' ', b'O', b'K'], b""),
            "\u{FFFD} OK"
        );
    }
}
