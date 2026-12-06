//! Native Win32 SetupAPI + CfgMgr32 read-only keyboard enumeration and parent
//! USB/Bluetooth product-name resolution.
//!
//! All Win32 calls in this module are strictly read-only: device state is never
//! mutated here. Both present (enabled, disabled, errored) and non-present
//! (disconnected/phantom) keyboard devnodes in `GUID_DEVCLASS_KEYBOARD` are
//! enumerated and sorted deterministically.

use crate::model::{DeviceStatus, KeyboardDevice, is_generic_usb_or_hid_name};

/// CfgMgr32 problem code `CM_PROB_DISABLED` (`22`).
pub const CM_PROB_DISABLED_CODE: u32 = 22;

/// CfgMgr32 problem code `CM_PROB_PHANTOM` (`45`) for disconnected/non-present devices.
pub const CM_PROB_PHANTOM_CODE: u32 = 45;

/// Maximum number of parent devnode hops walked when resolving USB/Bluetooth
/// product names and ancestor enumerators.
const MAX_PARENT_WALK_DEPTH: usize = 3;

/// Metadata read from a single ancestor devnode during parent-tree walking.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct AncestorInfo {
    pub bus_reported_desc: Option<String>,
    pub friendly_name: Option<String>,
    pub device_desc: Option<String>,
    pub enumerator: Option<String>,
}

/// Maps CfgMgr32 devnode presence and problem code into a [`DeviceStatus`].
///
/// - `!present || problem_code == 45` → [`DeviceStatus::Disconnected`]
/// - `problem_code == 0` → [`DeviceStatus::Enabled`]
/// - `problem_code == 22` → [`DeviceStatus::Disabled`]
/// - any other non-zero code → [`DeviceStatus::Problem`]
pub(crate) fn status_from_devnode(present: bool, problem_code: u32) -> DeviceStatus {
    if !present || problem_code == CM_PROB_PHANTOM_CODE {
        DeviceStatus::Disconnected
    } else if problem_code == 0 {
        DeviceStatus::Enabled
    } else if problem_code == CM_PROB_DISABLED_CODE {
        DeviceStatus::Disabled
    } else {
        DeviceStatus::Problem(problem_code)
    }
}

/// Picks the first non-empty, non-generic device name from an ordered list of
/// device / parent-devnode candidates.
pub(crate) fn pick_best_parent_name(candidates: &[String]) -> Option<String> {
    candidates
        .iter()
        .map(|candidate| candidate.trim())
        .find(|candidate| !candidate.is_empty() && !is_generic_usb_or_hid_name(candidate))
        .map(str::to_string)
}

/// Decodes a little-endian UTF-16 byte buffer up to the first NUL unit,
/// returning `None` when empty or whitespace-only.
pub(crate) fn parse_utf16_sz(bytes: &[u8]) -> Option<String> {
    let mut units = Vec::with_capacity(bytes.len() / 2);
    for chunk in bytes.chunks_exact(2) {
        let unit = u16::from_le_bytes([chunk[0], chunk[1]]);
        if unit == 0 {
            break;
        }
        units.push(unit);
    }

    let decoded = String::from_utf16_lossy(&units);
    let trimmed = decoded.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Decodes a little-endian UTF-16 `REG_MULTI_SZ` byte buffer into non-empty
/// trimmed strings, stopping at the double-NUL terminator (first empty entry).
pub(crate) fn parse_utf16_multi_sz(bytes: &[u8]) -> Vec<String> {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
        .collect();

    let mut result = Vec::new();
    for segment in units.split(|&unit| unit == 0) {
        if segment.is_empty() {
            break;
        }
        let decoded = String::from_utf16_lossy(segment);
        let trimmed = decoded.trim();
        if !trimmed.is_empty() {
            result.push(trimmed.to_string());
        }
    }
    result
}

/// Returns `true` for motherboard/system bus enumerators whose device names
/// (e.g. `"PCI to ISA Bridge"`, `"Intel(R) USB 3.10 eXtensible Host Controller"`,
/// `"Microsoft ACPI-Compliant System"`) must never be adopted as a keyboard's
/// product name.
fn is_system_bus_enumerator(enumerator: &str) -> bool {
    matches!(
        enumerator.trim().to_ascii_uppercase().as_str(),
        "PCI" | "ACPI" | "ACPI_HAL" | "HTREE" | "ROOT" | "SWD" | "ISAPNP"
    )
}

fn is_usb_hub_label(label: &str) -> bool {
    let lower = label.trim().to_ascii_lowercase();
    lower == "generic usb hub"
        || lower == "generic superspeed usb hub"
        || lower == "usb root hub"
        || lower.starts_with("usb root hub (")
}

fn is_usb_hub_ancestor(ancestor: &AncestorInfo) -> bool {
    ancestor.device_desc.as_deref().is_some_and(is_usb_hub_label)
        || ancestor
            .friendly_name
            .as_deref()
            .is_some_and(is_usb_hub_label)
        || ancestor
            .bus_reported_desc
            .as_deref()
            .is_some_and(is_usb_hub_label)
}

/// Resolves `(parent_product_name, parent_enumerator)` from the device's own
/// `BusReportedDeviceDesc` and up to 3 ancestor devnodes.
///
/// Stops climbing once a system bus controller (`PCI`, `ACPI`, `ACPI_HAL`,
/// `HTREE`, `ROOT`, `SWD`, `ISAPNP`) or USB hub/root-hub boundary is reached so
/// motherboard bridges and host controllers never masquerade as keyboard names.
pub(crate) fn resolve_ancestor_metadata(
    own_bus_reported_desc: Option<&str>,
    ancestors: &[AncestorInfo],
) -> (Option<String>, Option<String>) {
    let mut candidates = Vec::new();
    if let Some(own) = own_bus_reported_desc
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        candidates.push(own.to_string());
    }

    let mut parent_enumerator: Option<String> = None;

    for ancestor in ancestors.iter().take(MAX_PARENT_WALK_DEPTH) {
        let anc_enum = ancestor
            .enumerator
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        if let Some(en) = anc_enum {
            let upper = en.to_ascii_uppercase();
            let should_take = match parent_enumerator.as_deref() {
                None => true,
                Some(prev) => {
                    let prev_upper = prev.to_ascii_uppercase();
                    if matches!(upper.as_str(), "BTHENUM" | "BTHLEDEVICE")
                        && !matches!(prev_upper.as_str(), "BTHENUM" | "BTHLEDEVICE")
                    {
                        true
                    } else {
                        prev_upper == "HID"
                            && upper != "HID"
                            && !is_system_bus_enumerator(en)
                    }
                }
            };
            if should_take {
                parent_enumerator = Some(en.to_string());
            }
        }

        if anc_enum.is_some_and(is_system_bus_enumerator) || is_usb_hub_ancestor(ancestor) {
            break;
        }

        for field in [
            ancestor.bus_reported_desc.as_deref(),
            ancestor.friendly_name.as_deref(),
            ancestor.device_desc.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            let trimmed = field.trim();
            if !trimmed.is_empty() {
                candidates.push(trimmed.to_string());
            }
        }
    }

    (pick_best_parent_name(&candidates), parent_enumerator)
}

/// Sort rank placing active devices first and disconnected phantoms last.
pub(crate) fn status_sort_rank(status: DeviceStatus) -> u8 {
    match status {
        DeviceStatus::Enabled => 0,
        DeviceStatus::Disabled => 1,
        DeviceStatus::Problem(_) => 2,
        DeviceStatus::Disconnected => 3,
    }
}

/// Sorts keyboards deterministically by status rank (`Enabled`, `Disabled`,
/// `Problem(_)`, `Disconnected`), then case-insensitive `friendly_name`, then
/// case-insensitive `instance_id` (with exact-case tie-break).
pub(crate) fn sort_keyboards(devices: &mut [KeyboardDevice]) {
    devices.sort_by(|a, b| {
        status_sort_rank(a.status)
            .cmp(&status_sort_rank(b.status))
            .then_with(|| {
                a.friendly_name
                    .to_ascii_lowercase()
                    .cmp(&b.friendly_name.to_ascii_lowercase())
            })
            .then_with(|| {
                a.instance_id
                    .to_ascii_lowercase()
                    .cmp(&b.instance_id.to_ascii_lowercase())
            })
            .then_with(|| a.instance_id.cmp(&b.instance_id))
    });
}

#[cfg(windows)]
mod win32 {
    use std::mem::size_of;
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        CM_DEVNODE_STATUS_FLAGS, CM_Get_DevNode_PropertyW, CM_Get_DevNode_Status, CM_Get_Parent,
        CM_LOCATE_DEVNODE_PHANTOM, CM_Locate_DevNodeW, CM_PROB, CM_PROB_PHANTOM, CR_BUFFER_SMALL,
        CR_SUCCESS, DN_HAS_PROBLEM, GUID_DEVCLASS_KEYBOARD, HDEVINFO,
        SETUP_DI_REGISTRY_PROPERTY, SP_DEVINFO_DATA, SPDRP_DEVICEDESC, SPDRP_ENUMERATOR_NAME,
        SPDRP_FRIENDLYNAME, SPDRP_HARDWAREID, SPDRP_MFG, SetupDiDestroyDeviceInfoList,
        SetupDiEnumDeviceInfo, SetupDiGetClassDevsW, SetupDiGetDeviceInstanceIdW,
        SetupDiGetDevicePropertyW, SetupDiGetDeviceRegistryPropertyW,
    };
    use windows_sys::Win32::Devices::Properties::{
        DEVPROP_TYPE_STRING, DEVPROP_TYPE_UINT32, DEVPROPTYPE,
        DEVPKEY_Device_BusReportedDeviceDesc, DEVPKEY_Device_DeviceDesc,
        DEVPKEY_Device_EnumeratorName, DEVPKEY_Device_FriendlyName, DEVPKEY_Device_Parent,
        DEVPKEY_Device_RemovalPolicy,
    };
    use windows_sys::Win32::Foundation::{
        DEVPROPKEY, ERROR_INSUFFICIENT_BUFFER, ERROR_NO_MORE_ITEMS, GetLastError,
        INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::System::Registry::{REG_EXPAND_SZ, REG_MULTI_SZ, REG_SZ};

    use super::{
        AncestorInfo, MAX_PARENT_WALK_DEPTH, parse_utf16_multi_sz, parse_utf16_sz,
        resolve_ancestor_metadata, sort_keyboards, status_from_devnode,
    };
    use crate::model::{DeviceStatus, KeyboardDevice, classify_origin};

    /// RAII guard for a Win32 `HDEVINFO` device information set handle.
    struct DeviceInfoSet {
        handle: HDEVINFO,
    }

    impl DeviceInfoSet {
        fn open_keyboard_class() -> Result<Self, String> {
            // SAFETY: `GUID_DEVCLASS_KEYBOARD` is a valid static GUID; null enumerator
            // and null parent HWND are valid; `flags = 0` (no `DIGCF_PRESENT`) performs
            // a strictly read-only enumeration of present and non-present keyboards.
            let handle =
                unsafe { SetupDiGetClassDevsW(&GUID_DEVCLASS_KEYBOARD, null(), null_mut(), 0) };
            if handle == INVALID_HANDLE_VALUE as HDEVINFO || handle == 0 {
                // SAFETY: `GetLastError` reads the calling thread's last error code.
                let err = unsafe { GetLastError() };
                return Err(format!(
                    "SetupDiGetClassDevsW(GUID_DEVCLASS_KEYBOARD) failed with Win32 error {err}"
                ));
            }
            Ok(Self { handle })
        }

        fn raw(&self) -> HDEVINFO {
            self.handle
        }
    }

    impl Drop for DeviceInfoSet {
        fn drop(&mut self) {
            // SAFETY: `self.handle` was validated in `open_keyboard_class` and is
            // released exactly once on drop.
            unsafe {
                SetupDiDestroyDeviceInfoList(self.handle);
            }
        }
    }

    fn read_instance_id(hdevinfo: HDEVINFO, dev_info: &SP_DEVINFO_DATA) -> Option<String> {
        let mut required_chars: u32 = 0;

        // SAFETY: Querying required WCHAR length with a null buffer and zero size
        // is documented by `SetupDiGetDeviceInstanceIdW`.
        let ok = unsafe {
            SetupDiGetDeviceInstanceIdW(hdevinfo, dev_info, null_mut(), 0, &mut required_chars)
        };
        if ok == 0 {
            // SAFETY: `GetLastError` is valid immediately after a failed Win32 call.
            let err = unsafe { GetLastError() };
            if err != ERROR_INSUFFICIENT_BUFFER {
                return None;
            }
        }
        if required_chars == 0 {
            return None;
        }

        let mut buf = vec![0u16; required_chars as usize];
        // SAFETY: `buf` holds `required_chars` writable `u16` elements matching
        // `DeviceInstanceIdSize`.
        let ok = unsafe {
            SetupDiGetDeviceInstanceIdW(
                hdevinfo,
                dev_info,
                buf.as_mut_ptr(),
                required_chars,
                null_mut(),
            )
        };
        if ok == 0 {
            return None;
        }

        let end = buf.iter().position(|&unit| unit == 0).unwrap_or(buf.len());
        let decoded = String::from_utf16_lossy(&buf[..end]);
        let trimmed = decoded.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    }

    fn read_device_property_raw(
        hdevinfo: HDEVINFO,
        dev_info: &SP_DEVINFO_DATA,
        key: &DEVPROPKEY,
    ) -> Option<(DEVPROPTYPE, Vec<u8>)> {
        let mut prop_type: DEVPROPTYPE = 0;
        let mut required_bytes: u32 = 0;

        // SAFETY: Querying required byte size with null buffer and zero size is
        // documented by `SetupDiGetDevicePropertyW`.
        let ok = unsafe {
            SetupDiGetDevicePropertyW(
                hdevinfo,
                dev_info,
                key,
                &mut prop_type,
                null_mut(),
                0,
                &mut required_bytes,
                0,
            )
        };
        if ok == 0 {
            // SAFETY: `GetLastError` reads the calling thread's error state.
            let err = unsafe { GetLastError() };
            if err != ERROR_INSUFFICIENT_BUFFER {
                return None;
            }
        }
        if required_bytes == 0 {
            return None;
        }

        let mut buf = vec![0u8; required_bytes as usize];
        let mut actual_bytes: u32 = 0;
        // SAFETY: `buf` is allocated with `required_bytes` writable bytes.
        let ok = unsafe {
            SetupDiGetDevicePropertyW(
                hdevinfo,
                dev_info,
                key,
                &mut prop_type,
                buf.as_mut_ptr(),
                required_bytes,
                &mut actual_bytes,
                0,
            )
        };
        if ok == 0 {
            return None;
        }

        let valid_len = if actual_bytes > 0 {
            (actual_bytes as usize).min(buf.len())
        } else {
            buf.len()
        };
        buf.truncate(valid_len);
        Some((prop_type, buf))
    }

    fn read_device_property_string(
        hdevinfo: HDEVINFO,
        dev_info: &SP_DEVINFO_DATA,
        key: &DEVPROPKEY,
    ) -> Option<String> {
        let (prop_type, bytes) = read_device_property_raw(hdevinfo, dev_info, key)?;
        if prop_type != DEVPROP_TYPE_STRING {
            return None;
        }
        parse_utf16_sz(&bytes)
    }

    fn read_device_property_u32(
        hdevinfo: HDEVINFO,
        dev_info: &SP_DEVINFO_DATA,
        key: &DEVPROPKEY,
    ) -> Option<u32> {
        let (prop_type, bytes) = read_device_property_raw(hdevinfo, dev_info, key)?;
        if prop_type != DEVPROP_TYPE_UINT32 || bytes.len() < size_of::<u32>() {
            return None;
        }
        Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn read_registry_property_raw(
        hdevinfo: HDEVINFO,
        dev_info: &SP_DEVINFO_DATA,
        property: SETUP_DI_REGISTRY_PROPERTY,
    ) -> Option<(u32, Vec<u8>)> {
        let mut reg_type: u32 = 0;
        let mut required_bytes: u32 = 0;

        // SAFETY: Querying required byte size with a null buffer and zero size is
        // documented by `SetupDiGetDeviceRegistryPropertyW`.
        let ok = unsafe {
            SetupDiGetDeviceRegistryPropertyW(
                hdevinfo,
                dev_info,
                property,
                &mut reg_type,
                null_mut(),
                0,
                &mut required_bytes,
            )
        };
        if ok == 0 {
            // SAFETY: `GetLastError` reads the calling thread's error state.
            let err = unsafe { GetLastError() };
            if err != ERROR_INSUFFICIENT_BUFFER {
                return None;
            }
        }
        if required_bytes == 0 {
            return None;
        }

        let mut buf = vec![0u8; required_bytes as usize];
        let mut actual_bytes: u32 = 0;
        // SAFETY: `buf` is allocated with `required_bytes` writable bytes.
        let ok = unsafe {
            SetupDiGetDeviceRegistryPropertyW(
                hdevinfo,
                dev_info,
                property,
                &mut reg_type,
                buf.as_mut_ptr(),
                required_bytes,
                &mut actual_bytes,
            )
        };
        if ok == 0 {
            return None;
        }

        let valid_len = if actual_bytes > 0 {
            (actual_bytes as usize).min(buf.len())
        } else {
            buf.len()
        };
        buf.truncate(valid_len);
        Some((reg_type, buf))
    }

    fn read_registry_property_string(
        hdevinfo: HDEVINFO,
        dev_info: &SP_DEVINFO_DATA,
        property: SETUP_DI_REGISTRY_PROPERTY,
    ) -> Option<String> {
        let (reg_type, bytes) = read_registry_property_raw(hdevinfo, dev_info, property)?;
        if matches!(reg_type, REG_SZ | REG_EXPAND_SZ | REG_MULTI_SZ) {
            parse_utf16_sz(&bytes)
        } else {
            None
        }
    }

    fn read_registry_property_multi_sz(
        hdevinfo: HDEVINFO,
        dev_info: &SP_DEVINFO_DATA,
        property: SETUP_DI_REGISTRY_PROPERTY,
    ) -> Vec<String> {
        let Some((reg_type, bytes)) = read_registry_property_raw(hdevinfo, dev_info, property)
        else {
            return Vec::new();
        };

        if reg_type == REG_MULTI_SZ {
            parse_utf16_multi_sz(&bytes)
        } else if matches!(reg_type, REG_SZ | REG_EXPAND_SZ) {
            parse_utf16_sz(&bytes).into_iter().collect()
        } else {
            Vec::new()
        }
    }

    fn read_devnode_property_string(dev_inst: u32, key: &DEVPROPKEY) -> Option<String> {
        let mut prop_type: DEVPROPTYPE = 0;
        let mut size: u32 = 0;

        // SAFETY: Querying required byte length with null buffer and `size = 0` is
        // documented by `CM_Get_DevNode_PropertyW`.
        let cr = unsafe {
            CM_Get_DevNode_PropertyW(dev_inst, key, &mut prop_type, null_mut(), &mut size, 0)
        };
        if cr != CR_BUFFER_SMALL || size == 0 {
            return None;
        }

        let mut buf = vec![0u8; size as usize];
        // SAFETY: `buf` is allocated with `size` writable bytes.
        let cr = unsafe {
            CM_Get_DevNode_PropertyW(
                dev_inst,
                key,
                &mut prop_type,
                buf.as_mut_ptr(),
                &mut size,
                0,
            )
        };
        if cr != CR_SUCCESS || prop_type != DEVPROP_TYPE_STRING {
            return None;
        }

        let valid_len = (size as usize).min(buf.len());
        buf.truncate(valid_len);
        parse_utf16_sz(&buf)
    }

    fn locate_phantom_devinst(instance_id: &str) -> Option<u32> {
        let wide: Vec<u16> = instance_id
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut dev_inst: u32 = 0;

        // SAFETY: `wide` is a NUL-terminated UTF-16 string; `CM_Locate_DevNodeW`
        // with `CM_LOCATE_DEVNODE_PHANTOM` is a strictly read-only lookup.
        let cr = unsafe {
            CM_Locate_DevNodeW(&mut dev_inst, wide.as_ptr(), CM_LOCATE_DEVNODE_PHANTOM)
        };
        if cr == CR_SUCCESS && dev_inst != 0 {
            Some(dev_inst)
        } else {
            None
        }
    }

    fn next_parent_devinst(
        initial_context: Option<(HDEVINFO, &SP_DEVINFO_DATA)>,
        current_inst: u32,
    ) -> Option<u32> {
        let mut parent_inst: u32 = 0;

        // SAFETY: `CM_Get_Parent` performs a strictly read-only devnode tree lookup.
        let cr = unsafe { CM_Get_Parent(&mut parent_inst, current_inst, 0) };
        if cr == CR_SUCCESS && parent_inst != 0 && parent_inst != current_inst {
            return Some(parent_inst);
        }

        // For disconnected/phantom devnodes `CM_Get_Parent` returns `CR_NO_SUCH_DEVNODE`,
        // so fall back to reading `DEVPKEY_Device_Parent` and locating the phantom parent.
        let parent_id = match initial_context {
            Some((hdevinfo, dev_info)) => {
                read_device_property_string(hdevinfo, dev_info, &DEVPKEY_Device_Parent)
            }
            None => read_devnode_property_string(current_inst, &DEVPKEY_Device_Parent),
        }?;

        let located = locate_phantom_devinst(&parent_id)?;
        if located != current_inst {
            Some(located)
        } else {
            None
        }
    }

    fn collect_ancestors(hdevinfo: HDEVINFO, dev_info: &SP_DEVINFO_DATA) -> Vec<AncestorInfo> {
        let mut ancestors = Vec::with_capacity(MAX_PARENT_WALK_DEPTH);
        let mut current_inst = dev_info.DevInst;

        for depth in 0..MAX_PARENT_WALK_DEPTH {
            let initial_ctx = if depth == 0 {
                Some((hdevinfo, dev_info))
            } else {
                None
            };
            let Some(parent_inst) = next_parent_devinst(initial_ctx, current_inst) else {
                break;
            };

            ancestors.push(AncestorInfo {
                bus_reported_desc: read_devnode_property_string(
                    parent_inst,
                    &DEVPKEY_Device_BusReportedDeviceDesc,
                ),
                friendly_name: read_devnode_property_string(
                    parent_inst,
                    &DEVPKEY_Device_FriendlyName,
                ),
                device_desc: read_devnode_property_string(
                    parent_inst,
                    &DEVPKEY_Device_DeviceDesc,
                ),
                enumerator: read_devnode_property_string(
                    parent_inst,
                    &DEVPKEY_Device_EnumeratorName,
                ),
            });

            current_inst = parent_inst;
        }

        ancestors
    }

    pub fn enumerate_keyboards() -> Result<Vec<KeyboardDevice>, String> {
        let dev_set = DeviceInfoSet::open_keyboard_class()?;
        let mut devices = Vec::new();
        let mut index: u32 = 0;

        loop {
            let mut dev_info = SP_DEVINFO_DATA {
                cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };

            // SAFETY: `dev_set.raw()` is a live `HDEVINFO` handle and `dev_info.cbSize`
            // is initialized to `size_of::<SP_DEVINFO_DATA>()`.
            let ok = unsafe { SetupDiEnumDeviceInfo(dev_set.raw(), index, &mut dev_info) };
            if ok == 0 {
                // SAFETY: `GetLastError` reads the calling thread's error state.
                let err = unsafe { GetLastError() };
                if err == ERROR_NO_MORE_ITEMS {
                    break;
                }
                return Err(format!(
                    "SetupDiEnumDeviceInfo failed at index {index} with Win32 error {err}"
                ));
            }
            index += 1;

            let Some(instance_id) = read_instance_id(dev_set.raw(), &dev_info) else {
                continue;
            };

            let mut status_flags: CM_DEVNODE_STATUS_FLAGS = 0;
            let mut raw_problem: CM_PROB = 0;
            // SAFETY: `CM_Get_DevNode_Status` is a strictly read-only status query.
            let cr = unsafe {
                CM_Get_DevNode_Status(&mut status_flags, &mut raw_problem, dev_info.DevInst, 0)
            };

            // Note: `CR_NO_SUCH_DEVNODE` and `CR_NO_SUCH_DEVINST` share value `13`;
            // any non-`CR_SUCCESS` status indicates a non-present / phantom devnode.
            let (raw_present, raw_problem_code) = if cr == CR_SUCCESS {
                let code = if (status_flags & DN_HAS_PROBLEM) != 0 {
                    raw_problem
                } else {
                    0
                };
                (true, code)
            } else {
                (false, CM_PROB_PHANTOM)
            };

            let status = status_from_devnode(raw_present, raw_problem_code);
            let present = status != DeviceStatus::Disconnected;
            let problem_code = if status == DeviceStatus::Disconnected && raw_problem_code == 0 {
                CM_PROB_PHANTOM
            } else {
                raw_problem_code
            };

            let friendly_name = read_device_property_string(
                dev_set.raw(),
                &dev_info,
                &DEVPKEY_Device_FriendlyName,
            )
            .or_else(|| {
                read_registry_property_string(dev_set.raw(), &dev_info, SPDRP_FRIENDLYNAME)
            })
            .or_else(|| {
                read_registry_property_string(dev_set.raw(), &dev_info, SPDRP_DEVICEDESC)
            })
            .unwrap_or_default();

            let manufacturer =
                read_registry_property_string(dev_set.raw(), &dev_info, SPDRP_MFG);
            let enumerator =
                read_registry_property_string(dev_set.raw(), &dev_info, SPDRP_ENUMERATOR_NAME);
            let hardware_ids =
                read_registry_property_multi_sz(dev_set.raw(), &dev_info, SPDRP_HARDWAREID);
            let removal_policy = read_device_property_u32(
                dev_set.raw(),
                &dev_info,
                &DEVPKEY_Device_RemovalPolicy,
            );
            let own_bus_reported = read_device_property_string(
                dev_set.raw(),
                &dev_info,
                &DEVPKEY_Device_BusReportedDeviceDesc,
            );

            let ancestors = collect_ancestors(dev_set.raw(), &dev_info);
            let (parent_product_name, parent_enumerator) =
                resolve_ancestor_metadata(own_bus_reported.as_deref(), &ancestors);

            let (origin, is_critical_input) = classify_origin(
                &instance_id,
                enumerator.as_deref(),
                parent_enumerator.as_deref(),
                removal_policy,
            );

            devices.push(KeyboardDevice {
                instance_id,
                friendly_name,
                parent_product_name,
                manufacturer,
                enumerator,
                hardware_ids,
                status,
                problem_code,
                present,
                origin,
                is_critical_input,
            });
        }

        sort_keyboards(&mut devices);
        Ok(devices)
    }
}

/// Enumerates all keyboard devices in `GUID_DEVCLASS_KEYBOARD` (both present
/// and disconnected/phantom) strictly read-only via SetupAPI and CfgMgr32.
#[cfg(windows)]
pub fn enumerate_keyboards() -> Result<Vec<KeyboardDevice>, String> {
    win32::enumerate_keyboards()
}

#[cfg(not(windows))]
pub fn enumerate_keyboards() -> Result<Vec<KeyboardDevice>, String> {
    Err("Win32 SetupAPI keyboard enumeration is only available on Windows".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::DeviceOrigin;

    fn utf16_bytes(text: &str) -> Vec<u8> {
        text.encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect()
    }

    fn sample_device(
        instance_id: &str,
        friendly_name: &str,
        status: DeviceStatus,
        present: bool,
    ) -> KeyboardDevice {
        KeyboardDevice {
            instance_id: instance_id.to_string(),
            friendly_name: friendly_name.to_string(),
            parent_product_name: None,
            manufacturer: None,
            enumerator: None,
            hardware_ids: Vec::new(),
            status,
            problem_code: match status {
                DeviceStatus::Enabled => 0,
                DeviceStatus::Disabled => CM_PROB_DISABLED_CODE,
                DeviceStatus::Problem(code) => code,
                DeviceStatus::Disconnected => CM_PROB_PHANTOM_CODE,
            },
            present,
            origin: DeviceOrigin::HidAmbiguous,
            is_critical_input: false,
        }
    }

    #[test]
    fn test_status_from_devnode_maps_enabled_disabled_problem_and_phantom() {
        assert_eq!(status_from_devnode(true, 0), DeviceStatus::Enabled);
        assert_eq!(status_from_devnode(true, 22), DeviceStatus::Disabled);
        assert_eq!(status_from_devnode(true, 10), DeviceStatus::Problem(10));
        assert_eq!(status_from_devnode(true, 45), DeviceStatus::Disconnected);
        assert_eq!(status_from_devnode(false, 45), DeviceStatus::Disconnected);
        assert_eq!(status_from_devnode(false, 0), DeviceStatus::Disconnected);
        assert_eq!(status_from_devnode(false, 22), DeviceStatus::Disconnected);
    }

    #[test]
    fn test_pick_best_parent_name_skips_generic_names() {
        let candidates = vec![
            "HID Keyboard Device".to_string(),
            "USB Input Device".to_string(),
            "Keychron K2".to_string(),
            "USB Composite Device".to_string(),
        ];
        assert_eq!(
            pick_best_parent_name(&candidates),
            Some("Keychron K2".to_string())
        );

        let all_generic = vec![
            "  ".to_string(),
            "HID Keyboard Device".to_string(),
            "USB Input Device".to_string(),
            "USB Composite Device".to_string(),
            "Generic USB Hub".to_string(),
            "USB Root Hub (USB 3.0)".to_string(),
        ];
        assert_eq!(pick_best_parent_name(&all_generic), None);
        assert_eq!(pick_best_parent_name(&[]), None);
    }

    #[test]
    fn test_parse_utf16_sz_and_multi_sz() {
        assert_eq!(
            parse_utf16_sz(&utf16_bytes("Standard PS/2 Keyboard\0trailing")),
            Some("Standard PS/2 Keyboard".to_string())
        );
        assert_eq!(parse_utf16_sz(&utf16_bytes("  Keychron K2 \0")), Some("Keychron K2".to_string()));
        assert_eq!(parse_utf16_sz(&utf16_bytes("   \0")), None);
        assert_eq!(parse_utf16_sz(&[]), None);

        let multi = utf16_bytes("HID\\VID_3554&PID_F567\0HID_DEVICE_SYSTEM_KEYBOARD\0\0IGNORED\0");
        assert_eq!(
            parse_utf16_multi_sz(&multi),
            vec![
                "HID\\VID_3554&PID_F567".to_string(),
                "HID_DEVICE_SYSTEM_KEYBOARD".to_string(),
            ]
        );
        assert!(parse_utf16_multi_sz(&utf16_bytes("\0\0")).is_empty());
        assert_eq!(
            parse_utf16_multi_sz(&utf16_bytes("ACPI\\MSI0007")),
            vec!["ACPI\\MSI0007".to_string()]
        );
    }

    #[test]
    fn test_resolve_ancestor_metadata_stops_at_system_bus_and_usb_hubs() {
        // Internal PS/2 keyboard whose immediate parent is PCI to ISA Bridge:
        // must NOT inherit PCI bridge name as parent_product_name.
        let ps2_ancestors = vec![
            AncestorInfo {
                bus_reported_desc: Some("PCI to ISA Bridge".to_string()),
                friendly_name: None,
                device_desc: Some("Intel(R) LPC Controller (HM570) - 438B".to_string()),
                enumerator: Some("PCI".to_string()),
            },
            AncestorInfo {
                bus_reported_desc: None,
                friendly_name: None,
                device_desc: Some("PCI Express Root Complex".to_string()),
                enumerator: Some("ACPI".to_string()),
            },
        ];
        assert_eq!(
            resolve_ancestor_metadata(None, &ps2_ancestors),
            (None, Some("PCI".to_string()))
        );

        // Generic USB keyboard plugged directly into Root Hub -> PCI Host Controller:
        // must stop at USB Root Hub and NOT inherit the PCI host controller name.
        let direct_usb_ancestors = vec![
            AncestorInfo {
                bus_reported_desc: None,
                friendly_name: None,
                device_desc: Some("USB Input Device".to_string()),
                enumerator: Some("USB".to_string()),
            },
            AncestorInfo {
                bus_reported_desc: None,
                friendly_name: None,
                device_desc: Some("USB Root Hub (USB 3.0)".to_string()),
                enumerator: Some("USB".to_string()),
            },
            AncestorInfo {
                bus_reported_desc: None,
                friendly_name: None,
                device_desc: Some("Intel(R) USB 3.10 eXtensible Host Controller".to_string()),
                enumerator: Some("PCI".to_string()),
            },
        ];
        assert_eq!(
            resolve_ancestor_metadata(None, &direct_usb_ancestors),
            (None, Some("USB".to_string()))
        );

        // Composite wireless USB keyboard: picks parent BusReportedDeviceDesc.
        let composite_usb_ancestors = vec![
            AncestorInfo {
                bus_reported_desc: Some("AJAZZ 2.4G 4K".to_string()),
                friendly_name: None,
                device_desc: Some("USB Input Device".to_string()),
                enumerator: Some("USB".to_string()),
            },
            AncestorInfo {
                bus_reported_desc: Some("AJAZZ 2.4G 4K".to_string()),
                friendly_name: None,
                device_desc: Some("USB Composite Device".to_string()),
                enumerator: Some("USB".to_string()),
            },
        ];
        assert_eq!(
            resolve_ancestor_metadata(None, &composite_usb_ancestors),
            (Some("AJAZZ 2.4G 4K".to_string()), Some("USB".to_string()))
        );

        // Bluetooth keyboard behind an intermediate HID ancestor:
        // upgrades parent_enumerator to BTHLEDEVICE and resolves product name.
        let bt_ancestors = vec![
            AncestorInfo {
                bus_reported_desc: None,
                friendly_name: None,
                device_desc: Some("HID-compliant device".to_string()),
                enumerator: Some("HID".to_string()),
            },
            AncestorInfo {
                bus_reported_desc: None,
                friendly_name: Some("Keychron K2 Pro".to_string()),
                device_desc: Some("Bluetooth HID Device".to_string()),
                enumerator: Some("BTHLEDEVICE".to_string()),
            },
        ];
        assert_eq!(
            resolve_ancestor_metadata(None, &bt_ancestors),
            (
                Some("Keychron K2 Pro".to_string()),
                Some("BTHLEDEVICE".to_string())
            )
        );

        // Own generic BusReportedDeviceDesc is skipped in favor of parent product name.
        assert_eq!(
            resolve_ancestor_metadata(Some("USB Input Device"), &composite_usb_ancestors),
            (Some("AJAZZ 2.4G 4K".to_string()), Some("USB".to_string()))
        );

        // Own non-generic BusReportedDeviceDesc wins even if parent is a system bus.
        assert_eq!(
            resolve_ancestor_metadata(Some("HHKB Professional Hybrid"), &ps2_ancestors),
            (
                Some("HHKB Professional Hybrid".to_string()),
                Some("PCI".to_string())
            )
        );
    }

    #[test]
    fn test_sort_keyboards_orders_by_status_name_and_instance_id() {
        let mut list = vec![
            sample_device("HID\\B", "Alpha", DeviceStatus::Disconnected, false),
            sample_device("HID\\A", "Beta", DeviceStatus::Problem(10), true),
            sample_device("HID\\C", "alpha", DeviceStatus::Disabled, true),
            sample_device("HID\\Z", "zeta", DeviceStatus::Enabled, true),
            sample_device("HID\\B", "Alpha", DeviceStatus::Enabled, true),
            sample_device("HID\\a", "Alpha", DeviceStatus::Enabled, true),
        ];

        sort_keyboards(&mut list);

        let summary: Vec<(&str, DeviceStatus)> = list
            .iter()
            .map(|d| (d.instance_id.as_str(), d.status))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("HID\\a", DeviceStatus::Enabled),
                ("HID\\B", DeviceStatus::Enabled),
                ("HID\\Z", DeviceStatus::Enabled),
                ("HID\\C", DeviceStatus::Disabled),
                ("HID\\A", DeviceStatus::Problem(10)),
                ("HID\\B", DeviceStatus::Disconnected),
            ]
        );
    }

    #[test]
    fn test_enumerate_keyboards_live_readonly_succeeds() {
        let list = enumerate_keyboards().expect("read-only keyboard enumeration must succeed");
        assert!(
            !list.is_empty(),
            "expected at least one keyboard devnode on this Windows machine"
        );

        for device in &list {
            assert!(
                !device.instance_id.trim().is_empty(),
                "every enumerated keyboard must have a non-empty instance_id"
            );
            if device.status == DeviceStatus::Disconnected {
                assert!(
                    !device.present,
                    "disconnected device {} must have present == false",
                    device.instance_id
                );
            } else {
                assert!(
                    device.present,
                    "non-disconnected device {} must have present == true",
                    device.instance_id
                );
            }
        }

        let enabled_count = list
            .iter()
            .filter(|d| d.status == DeviceStatus::Enabled)
            .count();
        assert_eq!(crate::model::active_keyboard_count(&list), enabled_count);

        // Verify deterministic sorting: status rank, then case-insensitive friendly_name,
        // then case-insensitive instance_id.
        for pair in list.windows(2) {
            let a = &pair[0];
            let b = &pair[1];
            let key_a = (
                status_sort_rank(a.status),
                a.friendly_name.to_ascii_lowercase(),
                a.instance_id.to_ascii_lowercase(),
            );
            let key_b = (
                status_sort_rank(b.status),
                b.friendly_name.to_ascii_lowercase(),
                b.instance_id.to_ascii_lowercase(),
            );
            assert!(
                key_a <= key_b,
                "devices not sorted deterministically: {a:?} appeared before {b:?}"
            );
        }
    }
}
