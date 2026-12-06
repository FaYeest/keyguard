//! Focused-only Win32 Raw Input (`RID_HEADER`) keyboard identification.
//!
//! # Privacy & Safety Guarantees
//! - Raw Input is registered exclusively with `dwFlags = 0` (**never**
//!   `RIDEV_INPUTSINK`), so `WM_INPUT` is delivered **only** while KeyGuard's
//!   own window has foreground focus.
//! - On `WM_INPUT`, only `GetRawInputData(..., RID_HEADER, ...)` is called to
//!   obtain the source `hDevice` handle. `RID_INPUT` and `RAWKEYBOARD` are
//!   **never** requested or read, so keystrokes, scan codes, virtual keys, and
//!   characters are never observed or buffered.
//! - `SetWindowSubclass` state is reference-counted with `Arc` and released at
//!   most once via `RemoveWindowSubclass` either on `RawInputGuard::drop` (when
//!   dropped on the window's owning UI thread) or on `WM_NCDESTROY`.

use std::hash::{Hash, Hasher};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use iced::Subscription;
use iced::futures::Stream;
use iced::futures::channel::mpsc::UnboundedReceiver;

use crate::model::normalize_instance_id;

/// Returns `true` when `segment` is a standard Win32 device interface GUID segment
/// formatted as `{xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx}` (36-char `8-4-4-4-12` hex
/// inside braces, optionally followed by a `\...` interface reference string).
fn is_interface_guid_segment(segment: &str) -> bool {
    let trimmed = segment.trim();
    let Some(rest) = trimmed.strip_prefix('{') else {
        return false;
    };
    let Some(close_idx) = rest.find('}') else {
        return false;
    };
    let inside = &rest[..close_idx];
    let after = &rest[close_idx + 1..];

    let bytes = inside.as_bytes();
    if bytes.len() != 36 {
        return false;
    }

    let valid_guid = bytes.iter().enumerate().all(|(idx, &byte)| match idx {
        8 | 13 | 18 | 23 => byte == b'-',
        _ => byte.is_ascii_hexdigit(),
    });

    valid_guid && (after.is_empty() || after.starts_with('\\'))
}

/// Normalizes a Win32 Raw Input `RIDI_DEVICENAME` path into a canonical PnP
/// `InstanceId` matching [`crate::model::normalize_instance_id`].
///
/// Accepts `\\?\` and `\??\` device-interface paths with 3 PnP segments
/// (`<Enumerator>#<DeviceId>#<InstanceId>`) and an optional trailing `{GUID}`
/// interface class segment. Returns `None` without panicking for empty,
/// malformed, incomplete, or virtual/RDP/Terminal Services paths (such as
/// `ROOT#RDP_KBD`, `ROOT#RDP_MOU`, or `SWD#`).
pub fn normalize_raw_input_path(device_name: &str) -> Option<String> {
    let trimmed = device_name.trim_matches(|ch: char| ch.is_whitespace() || ch == '\0');
    let rest = trimmed
        .strip_prefix(r"\\?\")
        .or_else(|| trimmed.strip_prefix(r"\??\"))?;

    if rest.is_empty() {
        return None;
    }

    let parts: Vec<&str> = rest.split('#').collect();
    let pnp_segments = match parts.as_slice() {
        [enumerator, device_id, instance_id, interface_guid]
            if is_interface_guid_segment(interface_guid) =>
        {
            [*enumerator, *device_id, *instance_id]
        }
        [enumerator, device_id, instance_id] if !is_interface_guid_segment(instance_id) => {
            [*enumerator, *device_id, *instance_id]
        }
        _ => return None,
    };

    let mut cleaned = ["", "", ""];
    for (slot, raw) in cleaned.iter_mut().zip(pnp_segments) {
        let seg = raw.trim();
        if seg.is_empty() || seg.contains('\\') {
            return None;
        }
        *slot = seg;
    }

    let enumerator_upper = cleaned[0].to_ascii_uppercase();
    let device_id_upper = cleaned[1].to_ascii_uppercase();

    // Reject virtual / Remote Desktop / Terminal Services / software-only paths.
    if matches!(enumerator_upper.as_str(), "ROOT" | "SWD" | "RDPBUS")
        || device_id_upper.starts_with("RDP_")
    {
        return None;
    }

    let joined = format!("{}\\{}\\{}", cleaned[0], cleaned[1], cleaned[2]);
    Some(normalize_instance_id(&joined))
}

#[cfg(windows)]
mod win32 {
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::ptr::null_mut;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use iced::futures::channel::mpsc::UnboundedSender;
    use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::Input::{
        GetRawInputData, GetRawInputDeviceInfoW, HRAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER,
        RID_HEADER, RIDEV_REMOVE, RIDI_DEVICENAME, RIM_TYPEKEYBOARD, RegisterRawInputDevices,
    };
    use windows_sys::Win32::UI::Shell::{
        DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowThreadProcessId, IsWindow, RIM_INPUT, WM_INPUT, WM_NCDESTROY,
    };

    use super::normalize_raw_input_path;

    /// USB HID Generic Desktop usage page (`0x01`).
    const HID_USAGE_PAGE_GENERIC: u16 = 0x01;
    /// USB HID Keyboard usage (`0x06`).
    const HID_USAGE_GENERIC_KEYBOARD: u16 = 0x06;
    /// Explicitly `0`: receive `WM_INPUT` ONLY while `hwnd` has foreground focus.
    /// NEVER set `RIDEV_INPUTSINK`.
    const FOCUSED_ONLY_RAW_INPUT_FLAGS: u32 = 0;
    /// Defensive upper bound on UTF-16 code units reported by `GetRawInputDeviceInfoW`.
    const MAX_DEVICE_NAME_CHARS: u32 = 32_768;

    /// Monotonically increasing ComCtl32 subclass ID so distinct guards never collide.
    static NEXT_SUBCLASS_ID: AtomicUsize = AtomicUsize::new(0x4B47_0001);
    /// Serializes process-wide keyboard `RegisterRawInputDevices` attach/detach
    /// calls together with the active registration count so an off-thread `Drop`
    /// can never race `RIDEV_REMOVE` past a concurrent attach.
    ///
    /// Never acquired from `raw_input_subclass_proc` or held across subclass
    /// install/remove calls, avoiding any window-message re-entrancy deadlock.
    static REGISTRATION_LOCK: Mutex<usize> = Mutex::new(0);

    pub(super) struct SubclassState {
        /// Cleared immediately on `RawInputGuard::drop` (and `WM_NCDESTROY`) so
        /// downstream receivers observe channel closure right away even if the
        /// guard drops off the UI thread while `hwnd` remains open.
        tx: Mutex<Option<UnboundedSender<String>>>,
        /// Set to `false` on `RawInputGuard::drop` so messages are ignored immediately
        /// even if the guard is dropped from a non-UI thread.
        active: AtomicBool,
        /// Tracks ownership of the single `Arc::into_raw` reference stored in
        /// ComCtl32's `dwrefdata`. Only the thread that flips this from `true` to
        /// `false` after `RemoveWindowSubclass` may call `Arc::from_raw`.
        attached: AtomicBool,
    }

    impl std::fmt::Debug for SubclassState {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("SubclassState")
                .field("active", &self.active.load(Ordering::Relaxed))
                .field("attached", &self.attached.load(Ordering::Relaxed))
                .finish()
        }
    }

    /// RAII guard for a focused-only keyboard Raw Input registration and ComCtl32
    /// window subclass.
    ///
    /// Dropping this guard unregisters keyboard Raw Input (`RIDEV_REMOVE`) and
    /// detaches the window subclass cleanly if still attached.
    #[derive(Debug)]
    pub struct RawInputGuard {
        hwnd: isize,
        subclass_id: usize,
        state: Arc<SubclassState>,
    }

    impl RawInputGuard {
        #[cfg(test)]
        pub(super) fn downgrade_state(&self) -> std::sync::Weak<SubclassState> {
            Arc::downgrade(&self.state)
        }

        #[cfg(test)]
        pub(super) fn subclass_id(&self) -> usize {
            self.subclass_id
        }
    }

    impl Drop for RawInputGuard {
        fn drop(&mut self) {
            self.state.active.store(false, Ordering::Release);
            // Release the sender outside the mutex so channel closure is immediate
            // even if `RawInputGuard` drops from a non-UI thread before `WM_NCDESTROY`.
            let dropped_tx = {
                self.state
                    .tx
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take()
            };
            drop(dropped_tx);

            // Serialize count decrement + `RIDEV_REMOVE` under `REGISTRATION_LOCK`
            // so a concurrent `attach_raw_input_to_hwnd` cannot have its fresh
            // registration clobbered by a delayed off-thread `RIDEV_REMOVE`.
            {
                let mut active_count = REGISTRATION_LOCK
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                *active_count = active_count.saturating_sub(1);
                if *active_count == 0 {
                    let remove_device = RAWINPUTDEVICE {
                        usUsagePage: HID_USAGE_PAGE_GENERIC,
                        usUsage: HID_USAGE_GENERIC_KEYBOARD,
                        dwFlags: RIDEV_REMOVE,
                        // Microsoft docs require `hwndTarget == NULL` with `RIDEV_REMOVE`.
                        hwndTarget: null_mut(),
                    };
                    // SAFETY: `remove_device` is a valid stack `RAWINPUTDEVICE` with
                    // `dwFlags = RIDEV_REMOVE` and `hwndTarget = null_mut()`.
                    unsafe {
                        RegisterRawInputDevices(
                            &remove_device,
                            1,
                            size_of::<RAWINPUTDEVICE>() as u32,
                        );
                    }
                }
            }

            if !self.state.attached.load(Ordering::Acquire) {
                return;
            }

            let hwnd = self.hwnd as HWND;
            // SAFETY: `IsWindow`, `GetWindowThreadProcessId`, and `GetCurrentThreadId`
            // are read-only Win32 queries safe to call with any HWND value.
            let on_window_thread = unsafe {
                IsWindow(hwnd) != 0
                    && GetWindowThreadProcessId(hwnd, null_mut()) == GetCurrentThreadId()
            };

            if on_window_thread {
                // SAFETY: We verified `hwnd` is a live window owned by the current UI
                // thread, matching ComCtl32's single-threaded subclass contract.
                let removed = unsafe {
                    RemoveWindowSubclass(hwnd, Some(raw_input_subclass_proc), self.subclass_id)
                };
                if removed != 0 && self.state.attached.swap(false, Ordering::AcqRel) {
                    let raw_ptr = Arc::as_ptr(&self.state);
                    // SAFETY: `RemoveWindowSubclass` succeeded on the window's owning
                    // thread and `attached` flipped `true -> false` exactly once, so no
                    // future callback can observe `dwrefdata` and we release the single
                    // `Arc::into_raw` strong reference created during attachment.
                    unsafe {
                        drop(Arc::from_raw(raw_ptr));
                    }
                }
            }
            // If dropped from another thread while `hwnd` is still alive, `active` is
            // already `false`, `tx` is already closed, and `WM_NCDESTROY` on the UI
            // thread will remove the subclass and release the remaining `Arc` ref.
        }
    }

    fn read_raw_input_device_instance_id(lparam: LPARAM) -> Option<String> {
        let mut header = RAWINPUTHEADER::default();
        let mut header_size = size_of::<RAWINPUTHEADER>() as u32;

        // SAFETY: Strictly queries `RID_HEADER` only (NEVER `RID_INPUT` / `RAWKEYBOARD`).
        // `header` is a properly aligned writable `RAWINPUTHEADER` matching `header_size`.
        let copied = unsafe {
            GetRawInputData(
                lparam as HRAWINPUT,
                RID_HEADER,
                (&mut header as *mut RAWINPUTHEADER).cast::<c_void>(),
                &mut header_size,
                size_of::<RAWINPUTHEADER>() as u32,
            )
        };
        if copied == u32::MAX || (copied as usize) < size_of::<RAWINPUTHEADER>() {
            return None;
        }
        if header.dwType != RIM_TYPEKEYBOARD || header.hDevice.is_null() {
            return None;
        }

        // For `RIDI_DEVICENAME`, `GetRawInputDeviceInfoW` reports `char_count` in
        // UTF-16 `WCHAR` (`u16`) code units, NOT bytes.
        let mut char_count: u32 = 0;
        // SAFETY: Querying required character count with `pData = null_mut()`.
        let query_res = unsafe {
            GetRawInputDeviceInfoW(
                header.hDevice,
                RIDI_DEVICENAME,
                null_mut(),
                &mut char_count,
            )
        };
        if query_res == u32::MAX || char_count == 0 || char_count > MAX_DEVICE_NAME_CHARS {
            return None;
        }

        let mut buf = vec![0u16; char_count as usize];
        let mut buf_chars = char_count;
        // SAFETY: `buf` holds `buf_chars` writable `u16` elements for `RIDI_DEVICENAME`.
        let read_res = unsafe {
            GetRawInputDeviceInfoW(
                header.hDevice,
                RIDI_DEVICENAME,
                buf.as_mut_ptr().cast::<c_void>(),
                &mut buf_chars,
            )
        };
        if read_res == u32::MAX || read_res == 0 {
            return None;
        }

        let valid_len = (read_res as usize).min(buf.len());
        let slice = &buf[..valid_len];
        let end = slice.iter().position(|&unit| unit == 0).unwrap_or(slice.len());
        let raw_name = String::from_utf16_lossy(&slice[..end]);
        normalize_raw_input_path(&raw_name)
    }

    pub(super) unsafe extern "system" fn raw_input_subclass_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        uidsubclass: usize,
        dwrefdata: usize,
    ) -> LRESULT {
        if msg == WM_INPUT && dwrefdata != 0 {
            // Defense in depth: only react to foreground `RIM_INPUT` messages
            // (`GET_RAWINPUT_CODE_WPARAM(wparam) == RIM_INPUT`).
            if (wparam & 0xFF) as u32 == RIM_INPUT {
                // SAFETY: While this subclass is installed on `hwnd`'s UI thread,
                // `dwrefdata` points to a live `Arc<SubclassState>` whose strong count
                // is held by the subclass until after `RemoveWindowSubclass`.
                let state = unsafe { &*(dwrefdata as *const SubclassState) };
                if state.active.load(Ordering::Acquire) {
                    if let Some(instance_id) = read_raw_input_device_instance_id(lparam) {
                        let tx_guard = state.tx.lock().unwrap_or_else(|e| e.into_inner());
                        if let Some(tx) = tx_guard.as_ref() {
                            let _ = tx.unbounded_send(instance_id);
                        }
                    }
                }
            }
            // SAFETY: Always chain to `DefSubclassProc` so Win32 / winit finish
            // default `WM_INPUT` processing cleanly.
            return unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
        }

        if msg == WM_NCDESTROY {
            let should_release = if dwrefdata != 0 {
                // SAFETY: `dwrefdata` is still valid until after `RemoveWindowSubclass`
                // and `Arc::from_raw` below.
                let state = unsafe { &*(dwrefdata as *const SubclassState) };
                state.active.store(false, Ordering::Release);
                let dropped_tx = { state.tx.lock().unwrap_or_else(|e| e.into_inner()).take() };
                drop(dropped_tx);
                state.attached.swap(false, Ordering::AcqRel)
            } else {
                false
            };

            // SAFETY: Canonical ComCtl32 cleanup: remove subclass during `WM_NCDESTROY`
            // before chaining `DefSubclassProc`.
            unsafe {
                RemoveWindowSubclass(hwnd, Some(raw_input_subclass_proc), uidsubclass);
            }

            let result = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };

            if should_release {
                // SAFETY: `attached` flipped `true -> false` exactly once after
                // removing the subclass; release the single `Arc::into_raw` reference.
                unsafe {
                    drop(Arc::from_raw(dwrefdata as *const SubclassState));
                }
            }
            return result;
        }

        // SAFETY: Always chain every unhandled message to `DefSubclassProc`.
        unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
    }

    pub fn attach_raw_input_to_hwnd(
        hwnd: isize,
        tx: UnboundedSender<String>,
    ) -> Result<RawInputGuard, String> {
        if hwnd == 0 {
            return Err("Invalid window handle (null HWND)".to_string());
        }

        let raw_hwnd = hwnd as HWND;
        // SAFETY: `IsWindow`, `GetWindowThreadProcessId`, and `GetCurrentThreadId`
        // are read-only checks.
        let is_valid_window = unsafe { IsWindow(raw_hwnd) != 0 };
        if !is_valid_window {
            return Err(format!("HWND 0x{hwnd:X} is not a valid Win32 window"));
        }

        let owner_tid = unsafe { GetWindowThreadProcessId(raw_hwnd, null_mut()) };
        let current_tid = unsafe { GetCurrentThreadId() };
        if owner_tid != current_tid {
            return Err(format!(
                "attach_raw_input_to_hwnd must run on the window's UI thread (owner tid {owner_tid}, current tid {current_tid})"
            ));
        }

        let subclass_id = NEXT_SUBCLASS_ID.fetch_add(1, Ordering::Relaxed);
        let state = Arc::new(SubclassState {
            tx: Mutex::new(Some(tx)),
            active: AtomicBool::new(true),
            attached: AtomicBool::new(true),
        });
        let raw_state_ptr = Arc::into_raw(Arc::clone(&state)) as usize;

        // SAFETY: `raw_hwnd` is a valid window owned by the current thread, and
        // `raw_state_ptr` owns one `Arc` strong reference for the subclass.
        let installed = unsafe {
            SetWindowSubclass(
                raw_hwnd,
                Some(raw_input_subclass_proc),
                subclass_id,
                raw_state_ptr,
            )
        };
        if installed == 0 {
            // SAFETY: Subclass installation failed, so reclaim the raw `Arc` ref now.
            unsafe {
                drop(Arc::from_raw(raw_state_ptr as *const SubclassState));
            }
            return Err("SetWindowSubclass failed while attaching Raw Input handler".to_string());
        }

        let rid = RAWINPUTDEVICE {
            usUsagePage: HID_USAGE_PAGE_GENERIC,
            usUsage: HID_USAGE_GENERIC_KEYBOARD,
            dwFlags: FOCUSED_ONLY_RAW_INPUT_FLAGS,
            hwndTarget: raw_hwnd,
        };

        // Hold `REGISTRATION_LOCK` strictly around `RegisterRawInputDevices` and
        // the active count update so a concurrent off-thread `RawInputGuard::drop`
        // cannot emit `RIDEV_REMOVE` after this attach succeeds.
        let register_err = {
            let mut active_count = REGISTRATION_LOCK
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            // SAFETY: `rid` is a valid stack `RAWINPUTDEVICE` targeting `raw_hwnd`
            // with `dwFlags = 0` (focused-only, never `RIDEV_INPUTSINK`).
            let registered =
                unsafe { RegisterRawInputDevices(&rid, 1, size_of::<RAWINPUTDEVICE>() as u32) };
            if registered != 0 {
                *active_count += 1;
                None
            } else {
                // SAFETY: `GetLastError` reads the calling thread's last Win32 error code.
                Some(unsafe { GetLastError() })
            }
        };

        if let Some(err) = register_err {
            state.active.store(false, Ordering::Release);
            let dropped_tx = { state.tx.lock().unwrap_or_else(|e| e.into_inner()).take() };
            drop(dropped_tx);

            // Roll back the installed subclass cleanly outside `REGISTRATION_LOCK`.
            let removed = unsafe {
                RemoveWindowSubclass(raw_hwnd, Some(raw_input_subclass_proc), subclass_id)
            };
            if removed != 0 && state.attached.swap(false, Ordering::AcqRel) {
                // SAFETY: Subclass was removed before returning, reclaiming its ref.
                unsafe {
                    drop(Arc::from_raw(raw_state_ptr as *const SubclassState));
                }
            }
            return Err(format!(
                "RegisterRawInputDevices failed with Win32 error {err}"
            ));
        }

        Ok(RawInputGuard {
            hwnd,
            subclass_id,
            state,
        })
    }
}

#[cfg(not(windows))]
mod non_win32 {
    use iced::futures::channel::mpsc::UnboundedSender;

    /// Guard placeholder on non-Windows platforms.
    #[derive(Debug)]
    pub struct RawInputGuard;

    pub fn attach_raw_input_to_hwnd(
        _hwnd: isize,
        _tx: UnboundedSender<String>,
    ) -> Result<RawInputGuard, String> {
        Err("Win32 Raw Input keyboard identification is only available on Windows".to_string())
    }
}

#[cfg(windows)]
pub use win32::{RawInputGuard, attach_raw_input_to_hwnd};

#[cfg(not(windows))]
pub use non_win32::{RawInputGuard, attach_raw_input_to_hwnd};

/// Hashable identity wrapper around the shared receiver slot for
/// [`iced::Subscription::run_with`].
struct RawInputRxSlot(Arc<Mutex<Option<UnboundedReceiver<String>>>>);

impl Hash for RawInputRxSlot {
    fn hash<H: Hasher>(&self, state: &mut H) {
        Arc::as_ptr(&self.0).hash(state);
    }
}

/// Direct [`Stream`] wrapper around the shared [`UnboundedReceiver`] slot.
///
/// Pops one item per poll (zero intermediate buffering) and restores an open
/// receiver back into the shared slot if the Iced subscription stream is dropped
/// while the sender is still alive, allowing callers to toggle subscription
/// visibility cleanly without losing the receiver or buffered events.
struct RawInputStream {
    slot: Arc<Mutex<Option<UnboundedReceiver<String>>>>,
    rx: Option<UnboundedReceiver<String>>,
}

impl Stream for RawInputStream {
    type Item = String;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let Some(rx) = self.rx.as_mut() else {
            return Poll::Pending;
        };

        match Pin::new(rx).poll_next(cx) {
            Poll::Ready(Some(instance_id)) => Poll::Ready(Some(instance_id)),
            Poll::Ready(None) => {
                // Sender was dropped and channel drained; do not restore a closed receiver.
                self.rx = None;
                Poll::Ready(None)
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

impl Drop for RawInputStream {
    fn drop(&mut self) {
        if let Some(rx) = self.rx.take() {
            if let Ok(mut guard) = self.slot.lock() {
                if guard.is_none() {
                    *guard = Some(rx);
                }
            }
        }
    }
}

fn build_raw_input_stream(slot: &RawInputRxSlot) -> RawInputStream {
    let slot_arc = Arc::clone(&slot.0);
    let rx = slot_arc.lock().ok().and_then(|mut guard| guard.take());
    RawInputStream { slot: slot_arc, rx }
}

/// Creates an Iced [`Subscription`] that forwards normalized keyboard `InstanceId`s
/// produced by [`attach_raw_input_to_hwnd`].
pub fn raw_input_subscription(
    rx: Arc<Mutex<Option<UnboundedReceiver<String>>>>,
) -> Subscription<String> {
    Subscription::run_with(RawInputRxSlot(rx), build_raw_input_stream)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;
    use std::task::Waker;

    use iced::futures::StreamExt;

    fn poll_ready<F: Future>(fut: F) -> F::Output {
        let mut pinned = Box::pin(fut);
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        match pinned.as_mut().poll(&mut cx) {
            Poll::Ready(val) => val,
            Poll::Pending => panic!("expected future to resolve immediately"),
        }
    }

    #[test]
    fn test_normalize_raw_input_path_handles_case_guids_and_malformed_inputs() {
        assert_eq!(
            normalize_raw_input_path(
                r"\\?\ACPI#MSI0007#4&2c29d78a&0#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}"
            ),
            Some(r"ACPI\MSI0007\4&2C29D78A&0".to_string())
        );
        assert_eq!(
            normalize_raw_input_path(
                r"\\?\HID#VID_3554&PID_F567&MI_00#7&21015942&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}"
            ),
            Some(r"HID\VID_3554&PID_F567&MI_00\7&21015942&0&0000".to_string())
        );
        assert_eq!(
            normalize_raw_input_path(
                r"\??\USB#VID_046D&PID_C52B#6&1234&0&1#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}"
            ),
            Some(r"USB\VID_046D&PID_C52B\6&1234&0&1".to_string())
        );
        // Bluetooth HID where DeviceId contains a service GUID and trailing interface GUID
        assert_eq!(
            normalize_raw_input_path(
                r"\\?\BTHENUM#{00001124-0000-1000-8000-00805f9b34fb}#7&1234&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}"
            ),
            Some(r"BTHENUM\{00001124-0000-1000-8000-00805F9B34FB}\7&1234&0&0000".to_string())
        );
        // Valid 3-segment path without trailing interface GUID
        assert_eq!(
            normalize_raw_input_path(r"\\?\acpi#msi0007#4&2c29d78a&0"),
            Some(r"ACPI\MSI0007\4&2C29D78A&0".to_string())
        );
        // Optional Win32 reference string after trailing interface GUID
        assert_eq!(
            normalize_raw_input_path(
                r"\\?\HID#VID_046D&PID_C52B#7&1234&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}\kbd"
            ),
            Some(r"HID\VID_046D&PID_C52B\7&1234&0&0000".to_string())
        );

        // Malformed, empty, missing-segment, and virtual/RDP/SWD paths -> None (no panic)
        assert_eq!(normalize_raw_input_path(""), None);
        assert_eq!(normalize_raw_input_path("   "), None);
        assert_eq!(normalize_raw_input_path(r"\\?\"), None);
        assert_eq!(normalize_raw_input_path(r"\??\"), None);
        assert_eq!(normalize_raw_input_path("invalid-no-prefix"), None);
        assert_eq!(
            normalize_raw_input_path(
                r"\\?\ROOT#RDP_KBD#0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}"
            ),
            None
        );
        assert_eq!(
            normalize_raw_input_path(
                r"\\?\ROOT#RDP_MOU#0000#{378de44c-56ef-11d1-bc8c-00a0c91405dd}"
            ),
            None
        );
        assert_eq!(
            normalize_raw_input_path(
                r"\\?\SWD#KEYBOARD#0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}"
            ),
            None
        );
        assert_eq!(
            normalize_raw_input_path(
                r"\\?\ACPI#MSI0007#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}"
            ),
            None
        );
        assert_eq!(
            normalize_raw_input_path(
                r"\\?\ACPI##4&2c29d78a&0#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}"
            ),
            None
        );
        assert_eq!(
            normalize_raw_input_path(r"\\?\ACPI#MSI0007#4&2c29d78a&0#not-a-guid"),
            None
        );
        assert_eq!(
            normalize_raw_input_path(r"\\?\ACPI#MSI0007#4&2c29d78a&0#{}"),
            None
        );
        // Reject non-8-4-4-4-12 GUID shapes
        assert_eq!(
            normalize_raw_input_path(r"\\?\ACPI#MSI0007#4&2c29d78a&0#{deadbeef}"),
            None
        );
        assert_eq!(
            normalize_raw_input_path(
                r"\\?\ACPI#MSI0007#4&2c29d78a&0#{884b96c3-56ef-11d1-bc8c-00a0c91405d}"
            ),
            None
        );
        assert_eq!(
            normalize_raw_input_path(
                r"\\?\ACPI#MSI0007#4&2c29d78a&0#{884b96c356ef-11d1-bc8c-00a0c91405dd}"
            ),
            None
        );
        assert_eq!(
            normalize_raw_input_path(
                r"\\?\ACPI#MSI0007#4&2c29d78a&0#{884b96c3-56ef-11d1-bc8c-00a0c91405dz}"
            ),
            None
        );
        assert_eq!(
            normalize_raw_input_path(
                r"\\?\ACPI\MSI0007#4&2c29d78a&0#extra#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}"
            ),
            None
        );
    }

    #[test]
    fn test_attach_raw_input_rejects_null_hwnd() {
        let (tx, _rx) = iced::futures::channel::mpsc::unbounded();
        let err = attach_raw_input_to_hwnd(0, tx).expect_err("null HWND must be rejected");
        assert!(
            err.to_ascii_lowercase().contains("hwnd")
                || err.to_ascii_lowercase().contains("window"),
            "expected informative HWND error, got: {err}"
        );
    }

    #[test]
    fn test_raw_input_subscription_forwards_and_restores_slot_on_drop() {
        let (tx, rx) = iced::futures::channel::mpsc::unbounded();
        let slot = Arc::new(Mutex::new(Some(rx)));

        // Verify public Subscription builder constructs cleanly with stable identity.
        let sub = raw_input_subscription(Arc::clone(&slot));
        assert_eq!(sub.units(), 1);

        tx.unbounded_send(r"ACPI\MSI0007\4&2C29D78A&0".to_string())
            .unwrap();
        tx.unbounded_send(r"HID\VID_3554&PID_F567&MI_00\7&21015942&0&0000".to_string())
            .unwrap();

        {
            let mut stream = build_raw_input_stream(&RawInputRxSlot(Arc::clone(&slot)));
            let first = poll_ready(stream.next());
            assert_eq!(first.as_deref(), Some(r"ACPI\MSI0007\4&2C29D78A&0"));
            // Dropping the stream mid-flight while `tx` is still open restores `rx` to `slot`.
        }

        assert!(
            slot.lock().unwrap().is_some(),
            "receiver should be restored to slot when stream is canceled while sender is open"
        );

        // Re-subscribing picks up the next pending item seamlessly.
        let mut stream2 = build_raw_input_stream(&RawInputRxSlot(Arc::clone(&slot)));
        let second = poll_ready(stream2.next());
        assert_eq!(
            second.as_deref(),
            Some(r"HID\VID_3554&PID_F567&MI_00\7&21015942&0&0000")
        );

        drop(tx);
        assert_eq!(poll_ready(stream2.next()), None);
    }

    #[cfg(windows)]
    #[test]
    fn test_win32_raw_input_focused_only_flag_and_guard_lifetimes() {
        use std::mem::size_of;
        use std::ptr::{null, null_mut};

        use windows_sys::Win32::UI::Input::{
            GetRegisteredRawInputDevices, RAWINPUTDEVICE, RIDEV_INPUTSINK,
        };
        use windows_sys::Win32::UI::Shell::RemoveWindowSubclass;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, HWND_MESSAGE,
        };

        fn create_message_only_window() -> isize {
            let class_name: Vec<u16> = "STATIC\0".encode_utf16().collect();
            let hwnd = unsafe {
                CreateWindowExW(
                    0,
                    class_name.as_ptr(),
                    null(),
                    0,
                    0,
                    0,
                    0,
                    0,
                    HWND_MESSAGE,
                    null_mut(),
                    null_mut(),
                    null(),
                )
            };
            assert!(
                !hwnd.is_null(),
                "CreateWindowExW(HWND_MESSAGE) must succeed in Windows test"
            );
            hwnd as isize
        }

        fn registered_devices() -> Vec<RAWINPUTDEVICE> {
            let mut count: u32 = 0;
            let _ = unsafe {
                GetRegisteredRawInputDevices(
                    null_mut(),
                    &mut count,
                    size_of::<RAWINPUTDEVICE>() as u32,
                )
            };
            if count == 0 {
                return Vec::new();
            }
            let mut list = vec![RAWINPUTDEVICE::default(); count as usize];
            let res = unsafe {
                GetRegisteredRawInputDevices(
                    list.as_mut_ptr(),
                    &mut count,
                    size_of::<RAWINPUTDEVICE>() as u32,
                )
            };
            if res == u32::MAX {
                Vec::new()
            } else {
                list.truncate(res as usize);
                list
            }
        }

        // Scenario 1: Drop `RawInputGuard` BEFORE `DestroyWindow` (normal Identify exit).
        {
            let hwnd = create_message_only_window();
            let (tx, _rx) = iced::futures::channel::mpsc::unbounded();
            let guard = attach_raw_input_to_hwnd(hwnd, tx)
                .expect("attach_raw_input_to_hwnd must succeed on message-only HWND");
            let weak = guard.downgrade_state();
            let subclass_id = guard.subclass_id();

            // Verify privacy invariant: registered device has `dwFlags == 0` (NO `RIDEV_INPUTSINK`).
            let devs = registered_devices();
            let kbd_reg = devs
                .iter()
                .find(|d| d.usUsagePage == 0x01 && d.usUsage == 0x06)
                .expect("keyboard Raw Input device must be registered");
            assert_eq!(kbd_reg.dwFlags, 0, "dwFlags MUST be 0 (focused-only)");
            assert_eq!(
                kbd_reg.dwFlags & RIDEV_INPUTSINK,
                0,
                "RIDEV_INPUTSINK must NEVER be set"
            );
            assert_eq!(kbd_reg.hwndTarget as isize, hwnd);

            drop(guard);

            // Subclass removed, Raw Input unregistered, and SubclassState freed without leak.
            // Note: ComCtl32 v5.82 (loaded for unmanifested test binaries) exports
            // `SetWindowSubclass`, `RemoveWindowSubclass`, and `DefSubclassProc` by name,
            // whereas `GetWindowSubclass` is ordinal-only; calling `RemoveWindowSubclass`
            // again returning `0` proves the subclass is no longer installed.
            let still_subclassed = unsafe {
                RemoveWindowSubclass(
                    hwnd as _,
                    Some(win32::raw_input_subclass_proc),
                    subclass_id,
                )
            };
            assert_eq!(still_subclassed, 0, "subclass must already be removed on guard drop");
            assert!(
                weak.upgrade().is_none(),
                "SubclassState Arc must be freed with zero leak after guard drop"
            );
            assert!(
                !registered_devices()
                    .iter()
                    .any(|d| d.usUsagePage == 0x01 && d.usUsage == 0x06),
                "keyboard Raw Input registration must be removed on guard drop"
            );

            unsafe {
                DestroyWindow(hwnd as _);
            }
        }

        // Scenario 2: `DestroyWindow` (`WM_NCDESTROY`) runs BEFORE `RawInputGuard` drops.
        {
            let hwnd = create_message_only_window();
            let (tx, _rx) = iced::futures::channel::mpsc::unbounded();
            let guard = attach_raw_input_to_hwnd(hwnd, tx)
                .expect("attach_raw_input_to_hwnd must succeed for WM_NCDESTROY scenario");
            let weak = guard.downgrade_state();

            unsafe {
                DestroyWindow(hwnd as _);
            }

            // Guard still holds its single Arc ref while subclass released its ref in WM_NCDESTROY.
            assert_eq!(
                weak.strong_count(),
                1,
                "WM_NCDESTROY must release the subclass's Arc ref leaving only guard's ref"
            );

            // Dropping guard afterwards must NOT double-free and must release the final ref.
            drop(guard);
            assert!(
                weak.upgrade().is_none(),
                "SubclassState Arc must drop cleanly to 0 after WM_NCDESTROY + guard drop"
            );
        }

        // Scenario 3: Off-thread `RawInputGuard::drop` closes `tx` immediately while
        // `hwnd` is still alive, and `WM_NCDESTROY` releases the subclass ref cleanly.
        {
            let hwnd = create_message_only_window();
            let (tx, mut rx) = iced::futures::channel::mpsc::unbounded();
            let guard = attach_raw_input_to_hwnd(hwnd, tx)
                .expect("attach_raw_input_to_hwnd must succeed for off-thread drop scenario");
            let weak = guard.downgrade_state();

            std::thread::spawn(move || {
                drop(guard);
            })
            .join()
            .expect("off-thread drop worker must succeed");

            // Channel must close IMMEDIATELY on off-thread drop (before DestroyWindow).
            assert_eq!(
                poll_ready(rx.next()),
                None,
                "off-thread guard drop must immediately clear tx and close receiver"
            );
            assert!(
                !registered_devices()
                    .iter()
                    .any(|d| d.usUsagePage == 0x01 && d.usUsage == 0x06),
                "off-thread drop of last guard must remove Raw Input registration"
            );
            assert_eq!(
                weak.strong_count(),
                1,
                "only the subclass's Arc ref should remain until WM_NCDESTROY"
            );

            unsafe {
                DestroyWindow(hwnd as _);
            }
            assert!(
                weak.upgrade().is_none(),
                "WM_NCDESTROY must release the remaining subclass Arc ref cleanly"
            );
        }

        // Scenario 4: Overlapping guards — dropping an older guard off-thread while a
        // newer guard is active must NOT unregister Raw Input until the last guard drops.
        {
            let hwnd = create_message_only_window();
            let (tx1, mut rx1) = iced::futures::channel::mpsc::unbounded();
            let (tx2, _rx2) = iced::futures::channel::mpsc::unbounded();

            let guard1 = attach_raw_input_to_hwnd(hwnd, tx1).expect("first attach must succeed");
            let guard2 = attach_raw_input_to_hwnd(hwnd, tx2).expect("second attach must succeed");

            std::thread::spawn(move || {
                drop(guard1);
            })
            .join()
            .expect("off-thread drop of guard1 must succeed");

            assert_eq!(poll_ready(rx1.next()), None, "guard1 channel must close immediately");
            assert!(
                registered_devices()
                    .iter()
                    .any(|d| d.usUsagePage == 0x01 && d.usUsage == 0x06 && d.dwFlags == 0),
                "keyboard Raw Input must remain registered while guard2 is active"
            );

            drop(guard2);
            assert!(
                !registered_devices()
                    .iter()
                    .any(|d| d.usUsagePage == 0x01 && d.usUsage == 0x06),
                "keyboard Raw Input must be unregistered once final guard drops"
            );

            unsafe {
                DestroyWindow(hwnd as _);
            }
        }
    }
}
