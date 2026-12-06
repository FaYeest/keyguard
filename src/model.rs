//! Core domain types, device origin classification, and pure display/counting helpers.

use serde::{Deserialize, Serialize};

/// Win32 `CM_REMOVAL_POLICY_EXPECT_NO_REMOVAL` (`1`).
pub const CM_REMOVAL_POLICY_EXPECT_NO_REMOVAL: u32 = 1;
/// Win32 `CM_REMOVAL_POLICY_EXPECT_ORDERLY_REMOVAL` (`2`).
pub const CM_REMOVAL_POLICY_EXPECT_ORDERLY_REMOVAL: u32 = 2;
/// Win32 `CM_REMOVAL_POLICY_EXPECT_SURPRISE_REMOVAL` (`3`).
pub const CM_REMOVAL_POLICY_EXPECT_SURPRISE_REMOVAL: u32 = 3;

/// Runtime status of a keyboard device reported by Windows SetupAPI/CfgMgr32.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeviceStatus {
    Enabled,
    Disabled,
    Problem(u32),
    Disconnected,
}

/// Best-effort hardware bus / attachment classification for a keyboard device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeviceOrigin {
    InternalPs2,
    ExternalUsb,
    ExternalBluetooth,
    HidAmbiguous,
}

/// Snapshot of a single Windows keyboard devnode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyboardDevice {
    pub instance_id: String,
    pub friendly_name: String,
    pub parent_product_name: Option<String>,
    pub manufacturer: Option<String>,
    pub enumerator: Option<String>,
    pub hardware_ids: Vec<String>,
    pub status: DeviceStatus,
    pub problem_code: u32,
    pub present: bool,
    pub origin: DeviceOrigin,
    pub is_critical_input: bool,
}

/// Detected Windows version and `pnputil /force` capability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OsCapabilities {
    pub major: u32,
    pub minor: u32,
    pub build: u32,
    pub supports_pnputil_force: bool,
}

/// Mutating device action supported by KeyGuard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ActionKind {
    Disable,
    Enable,
}

/// Outcome of executing a `pnputil` enable/disable action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionOutcome {
    Applied,
    RebootRequired,
    NeedsWin11Force { exit_code: i32, output: String },
    Failed { exit_code: i32, output: String },
}

/// Normalizes a Windows PnP `InstanceId` by trimming surrounding whitespace and
/// uppercasing ASCII characters so lookups and comparisons are case-insensitive.
pub fn normalize_instance_id(id: &str) -> String {
    id.trim().to_ascii_uppercase()
}

/// Classifies a keyboard's attachment origin and whether Windows treats it as a
/// critical internal input device (`ACPI\` / `PS/2\`).
pub fn classify_origin(
    instance_id: &str,
    enumerator: Option<&str>,
    parent_enumerator: Option<&str>,
    removal_policy: Option<u32>,
) -> (DeviceOrigin, bool) {
    let norm_id = normalize_instance_id(instance_id);
    let enum_upper = enumerator.map(|s| s.trim().to_ascii_uppercase());
    let parent_upper = parent_enumerator.map(|s| s.trim().to_ascii_uppercase());

    if norm_id.starts_with("ACPI\\")
        || norm_id.starts_with("PS/2\\")
        || matches!(enum_upper.as_deref(), Some("ACPI" | "PS/2"))
    {
        return (DeviceOrigin::InternalPs2, true);
    }

    if norm_id.starts_with("BTHENUM\\")
        || norm_id.starts_with("BTHLEDEVICE\\")
        || matches!(enum_upper.as_deref(), Some("BTHENUM" | "BTHLEDEVICE"))
        || matches!(parent_upper.as_deref(), Some("BTHENUM" | "BTHLEDEVICE"))
    {
        return (DeviceOrigin::ExternalBluetooth, false);
    }

    let is_removable = matches!(
        removal_policy,
        Some(CM_REMOVAL_POLICY_EXPECT_ORDERLY_REMOVAL | CM_REMOVAL_POLICY_EXPECT_SURPRISE_REMOVAL)
    );

    if norm_id.starts_with("USB\\") || enum_upper.as_deref() == Some("USB") || is_removable {
        return (DeviceOrigin::ExternalUsb, false);
    }

    (DeviceOrigin::HidAmbiguous, false)
}

/// Counts only keyboards that are currently present and enabled.
///
/// Disconnected phantom (`CM_PROB_PHANTOM`), disabled, and errored devices are
/// never counted as usable fallback keyboards.
pub fn active_keyboard_count(devices: &[KeyboardDevice]) -> usize {
    devices
        .iter()
        .filter(|device| device.present && device.status == DeviceStatus::Enabled)
        .count()
}

/// Resolves the display label for a keyboard following KeyGuard's priority chain:
/// 1. Non-empty trimmed custom user alias
/// 2. Non-empty, non-generic `parent_product_name`
/// 3. Non-empty trimmed `friendly_name`
/// 4. Localized `unnamed_fallback`
pub fn effective_display_name(
    device: &KeyboardDevice,
    alias: Option<&str>,
    unnamed_fallback: &str,
) -> String {
    if let Some(custom) = alias.map(str::trim).filter(|s| !s.is_empty()) {
        return custom.to_string();
    }

    if let Some(parent) = device
        .parent_product_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !is_generic_usb_or_hid_name(s))
    {
        return parent.to_string();
    }

    let friendly = device.friendly_name.trim();
    if !friendly.is_empty() {
        return friendly.to_string();
    }

    unnamed_fallback.to_string()
}

/// Returns `true` when `name` is empty or matches a generic Windows USB/HID
/// class-driver label that should be skipped during parent product resolution.
pub fn is_generic_usb_or_hid_name(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return true;
    }

    let lower = trimmed.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "hid keyboard device"
            | "usb input device"
            | "usb composite device"
            | "generic usb hub"
            | "generic superspeed usb hub"
            | "usb root hub"
            | "hid-compliant device"
            | "hid-compliant keyboard"
            | "hid-compliant consumer control device"
            | "hid-compliant system controller"
            | "hid-compliant vendor-defined device"
            | "i2c hid device"
            | "bluetooth hid device"
    ) || lower.starts_with("usb root hub (")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_device(
        instance_id: &str,
        friendly_name: &str,
        parent_product_name: Option<&str>,
        status: DeviceStatus,
        problem_code: u32,
        present: bool,
    ) -> KeyboardDevice {
        KeyboardDevice {
            instance_id: instance_id.to_string(),
            friendly_name: friendly_name.to_string(),
            parent_product_name: parent_product_name.map(str::to_string),
            manufacturer: None,
            enumerator: None,
            hardware_ids: Vec::new(),
            status,
            problem_code,
            present,
            origin: DeviceOrigin::HidAmbiguous,
            is_critical_input: false,
        }
    }

    #[test]
    fn test_active_keyboard_count_excludes_phantom_and_disabled() {
        let mut devices = vec![
            sample_device(
                r"ACPI\MSI0007\4&2C29D78A&0",
                "Standard PS/2 Keyboard",
                None,
                DeviceStatus::Enabled,
                0,
                true,
            ),
            sample_device(
                r"HID\VID_046D&PID_C52B\7&1111&0&0000",
                "HID Keyboard Device",
                Some("Logitech MX Keys"),
                DeviceStatus::Disabled,
                22,
                true,
            ),
            sample_device(
                r"USB\VID_1234&PID_5678\6&2222&0&1",
                "USB Keyboard",
                None,
                DeviceStatus::Problem(10),
                10,
                true,
            ),
        ];

        for i in 0..14 {
            devices.push(sample_device(
                &format!(r"HID\VID_3554&PID_F567\PHANTOM_{i}"),
                "HID Keyboard Device",
                None,
                DeviceStatus::Disconnected,
                45,
                false,
            ));
        }

        assert_eq!(active_keyboard_count(&devices), 1);

        // Defensive check: a non-present device must never count as active even if tagged Enabled.
        devices.push(sample_device(
            r"HID\VID_9999&PID_0001\GHOST",
            "Ghost Keyboard",
            None,
            DeviceStatus::Enabled,
            0,
            false,
        ));
        assert_eq!(active_keyboard_count(&devices), 1);
        assert_eq!(active_keyboard_count(&[]), 0);
    }

    #[test]
    fn test_classify_origin_internal_usb_bluetooth_and_hid() {
        assert_eq!(
            classify_origin(r"ACPI\MSI0007\4&2C29D78A&0", Some("ACPI"), None, Some(1)),
            (DeviceOrigin::InternalPs2, true)
        );
        assert_eq!(
            classify_origin(r"acpi\pnp0303\4&1234&0", None, None, None),
            (DeviceOrigin::InternalPs2, true)
        );
        assert_eq!(
            classify_origin(r"PS/2\PNP0303\4&1234&0", None, None, None),
            (DeviceOrigin::InternalPs2, true)
        );

        assert_eq!(
            classify_origin(r"USB\VID_046D&PID_C52B\6&1234&0&1", Some("USB"), None, None),
            (DeviceOrigin::ExternalUsb, false)
        );
        assert_eq!(
            classify_origin(
                r"HID\VID_046D&PID_C52B&MI_00\7&1234&0&0000",
                Some("HID"),
                Some("USB"),
                Some(CM_REMOVAL_POLICY_EXPECT_SURPRISE_REMOVAL),
            ),
            (DeviceOrigin::ExternalUsb, false)
        );
        assert_eq!(
            classify_origin(
                r"HID\VID_046D&PID_C52B&MI_00\7&1234&0&0000",
                Some("HID"),
                Some("USB"),
                Some(CM_REMOVAL_POLICY_EXPECT_ORDERLY_REMOVAL),
            ),
            (DeviceOrigin::ExternalUsb, false)
        );

        assert_eq!(
            classify_origin(
                r"BTHENUM\{00001124-0000-1000-8000-00805F9B34FB}\7&1234",
                Some("BTHENUM"),
                None,
                Some(CM_REMOVAL_POLICY_EXPECT_SURPRISE_REMOVAL),
            ),
            (DeviceOrigin::ExternalBluetooth, false)
        );
        assert_eq!(
            classify_origin(
                r"HID\{00001812-0000-1000-8000-00805F9B34FB}\7&1234",
                Some("HID"),
                Some("BTHLEDEVICE"),
                Some(CM_REMOVAL_POLICY_EXPECT_SURPRISE_REMOVAL),
            ),
            (DeviceOrigin::ExternalBluetooth, false)
        );

        assert_eq!(
            classify_origin(
                r"HID\VID_3554&PID_F567&MI_00\7&21015942&0&0000",
                Some("HID"),
                Some("USB"),
                Some(1),
            ),
            (DeviceOrigin::HidAmbiguous, false)
        );
    }

    #[test]
    fn test_effective_display_name_priority() {
        let with_parent = sample_device(
            r"HID\VID_3434&PID_0221\7&1234&0&0000",
            "HID Keyboard Device",
            Some("Keychron K2 Pro"),
            DeviceStatus::Enabled,
            0,
            true,
        );
        assert_eq!(
            effective_display_name(&with_parent, Some("  My Desk Board  "), "(Unnamed Keyboard)"),
            "My Desk Board"
        );
        assert_eq!(
            effective_display_name(&with_parent, Some("   \t "), "(Unnamed Keyboard)"),
            "Keychron K2 Pro"
        );
        assert_eq!(
            effective_display_name(&with_parent, None, "(Unnamed Keyboard)"),
            "Keychron K2 Pro"
        );

        let with_generic_parent = sample_device(
            r"HID\VID_3434&PID_0221\7&1234&0&0001",
            "HID Keyboard Device",
            Some("USB Composite Device"),
            DeviceStatus::Enabled,
            0,
            true,
        );
        assert_eq!(
            effective_display_name(&with_generic_parent, None, "(Unnamed Keyboard)"),
            "HID Keyboard Device"
        );

        let without_parent = sample_device(
            r"ACPI\MSI0007\4&2C29D78A&0",
            "Standard PS/2 Keyboard",
            None,
            DeviceStatus::Enabled,
            0,
            true,
        );
        assert_eq!(
            effective_display_name(&without_parent, None, "(Unnamed Keyboard)"),
            "Standard PS/2 Keyboard"
        );

        let unnamed = sample_device(
            r"HID\VID_0000&PID_0000\0",
            "   ",
            None,
            DeviceStatus::Enabled,
            0,
            true,
        );
        assert_eq!(
            effective_display_name(&unnamed, Some("  "), "(Unnamed Keyboard)"),
            "(Unnamed Keyboard)"
        );
    }

    #[test]
    fn test_is_generic_usb_or_hid_name_filters_generic_labels() {
        assert!(is_generic_usb_or_hid_name("HID Keyboard Device"));
        assert!(is_generic_usb_or_hid_name("  hid keyboard device  "));
        assert!(is_generic_usb_or_hid_name("USB Input Device"));
        assert!(is_generic_usb_or_hid_name("USB Composite Device"));
        assert!(is_generic_usb_or_hid_name("Generic USB Hub"));
        assert!(is_generic_usb_or_hid_name("USB Root Hub (USB 3.0)"));
        assert!(is_generic_usb_or_hid_name("   "));

        assert!(!is_generic_usb_or_hid_name("Keychron K2 Pro"));
        assert!(!is_generic_usb_or_hid_name("Logitech MX Keys"));
        assert!(!is_generic_usb_or_hid_name("Standard PS/2 Keyboard"));
    }

    #[test]
    fn test_normalize_instance_id_uppercases_and_trims() {
        assert_eq!(
            normalize_instance_id(r" acpi\msi0007\4&2c29d78a&0 "),
            r"ACPI\MSI0007\4&2C29D78A&0"
        );
        assert_eq!(
            normalize_instance_id("\t hid\\vid_3554&pid_f567&mi_00\\7&21015942&0&0000 \r\n"),
            r"HID\VID_3554&PID_F567&MI_00\7&21015942&0&0000"
        );
    }
}
