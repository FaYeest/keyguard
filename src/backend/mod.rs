//! Backend abstraction (`KeyboardBackend`) and production Win32 implementation.

pub mod pnputil;

use std::sync::OnceLock;

use crate::model::{ActionKind, ActionOutcome, KeyboardDevice, OsCapabilities};

/// Platform boundary for OS capability probing, keyboard enumeration, device
/// enable/disable actions, On-Screen Keyboard launch, and system restart.
pub trait KeyboardBackend: Send + Sync {
    fn os_capabilities(&self) -> OsCapabilities;
    fn enumerate_keyboards(&self) -> Result<Vec<KeyboardDevice>, String>;
    fn execute_action(
        &self,
        action: ActionKind,
        device: &KeyboardDevice,
        supports_force: bool,
    ) -> ActionOutcome;
    fn launch_osk(&self) -> Result<(), String>;
    fn restart_windows(&self) -> Result<(), String>;
}

/// Production Windows backend backed by hidden `pnputil.exe`, Win32 Registry/Shell,
/// and (wired in Task 6) SetupAPI/CfgMgr32 keyboard enumeration.
#[derive(Debug, Default)]
pub struct Win32Backend {
    capabilities: OnceLock<OsCapabilities>,
}

impl Win32Backend {
    /// Creates a new [`Win32Backend`]. OS capabilities are probed lazily once on first query.
    pub fn new() -> Self {
        Self::default()
    }
}

impl KeyboardBackend for Win32Backend {
    fn os_capabilities(&self) -> OsCapabilities {
        *self
            .capabilities
            .get_or_init(pnputil::detect_os_capabilities)
    }

    fn enumerate_keyboards(&self) -> Result<Vec<KeyboardDevice>, String> {
        Err("SetupAPI enumeration not yet wired (Task 6)".to_string())
    }

    fn execute_action(
        &self,
        action: ActionKind,
        device: &KeyboardDevice,
        supports_force: bool,
    ) -> ActionOutcome {
        pnputil::run_pnputil_action(
            action,
            &device.instance_id,
            device.is_critical_input,
            supports_force,
        )
    }

    fn launch_osk(&self) -> Result<(), String> {
        pnputil::launch_osk()
    }

    fn restart_windows(&self) -> Result<(), String> {
        pnputil::trigger_windows_restart()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_backend_send_sync<T: KeyboardBackend>() {}

    #[test]
    fn test_win32_backend_is_send_sync_and_enumerate_stub_reports_task6() {
        assert_backend_send_sync::<Win32Backend>();

        let backend = Win32Backend::new();
        let err = backend
            .enumerate_keyboards()
            .expect_err("Task 5 leaves SetupAPI enumeration as a Task 6 stub");
        assert!(
            err.contains("Task 6"),
            "expected Task 6 placeholder message, got: {err}"
        );
    }
}
