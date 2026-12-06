//! Debounced Win32 `CM_Register_Notification` keyboard hotplug watcher.
//!
//! Subscribes to `GUID_DEVINTERFACE_KEYBOARD` arrival and removal events via
//! CfgMgr32 (`CM_Register_Notification`), collapses rapid PnP bursts across a
//! 250ms trailing quiet window, and unregisters cleanly when the Iced stream is
//! dropped.

use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

use iced::Subscription;
use iced::futures::{SinkExt, Stream, StreamExt};

/// Debounce quiet window for collapsing bursts of PnP keyboard interface events.
pub const HOTPLUG_DEBOUNCE_WINDOW: Duration = Duration::from_millis(250);

/// Trailing-edge debouncer reading raw PnP ticks from `rx`.
///
/// Waits for an initial signal, then drains follow-up signals until `debounce`
/// elapses without another arrival, before invoking `on_debounced()`. Exits
/// immediately when `rx` disconnects (without emitting a stale trailing tick)
/// or when `on_debounced()` returns `false`.
pub(crate) fn run_debouncer<F>(rx: &Receiver<()>, debounce: Duration, mut on_debounced: F)
where
    F: FnMut() -> bool,
{
    while rx.recv().is_ok() {
        let mut disconnected = false;
        loop {
            match rx.recv_timeout(debounce) {
                Ok(()) => continue,
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }

        if disconnected {
            break;
        }

        if !on_debounced() {
            break;
        }
    }
}

#[cfg(windows)]
mod win32 {
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::ptr::null_mut;
    use std::sync::mpsc::{self, SyncSender};
    use std::thread::{self, JoinHandle};

    use iced::futures::channel::mpsc::{self as async_mpsc, UnboundedReceiver};
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        CM_NOTIFY_ACTION, CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL,
        CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL, CM_NOTIFY_EVENT_DATA, CM_NOTIFY_FILTER,
        CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE, CM_Register_Notification,
        CM_Unregister_Notification, CR_SUCCESS, HCMNOTIFICATION,
    };
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::core::GUID;

    use super::{HOTPLUG_DEBOUNCE_WINDOW, run_debouncer};

    /// `GUID_DEVINTERFACE_KEYBOARD` (`{884B96C3-56EF-11D1-BC8C-00A0C91405DD}`).
    pub(super) const GUID_DEVINTERFACE_KEYBOARD: GUID =
        GUID::from_u128(0x884b96c3_56ef_11d1_bc8c_00a0c91405dd);

    /// Bounded channel capacity for raw PnP callback ticks.
    const RAW_TICK_CHANNEL_CAPACITY: usize = 64;

    /// CfgMgr32 PnP thread-pool notification callback.
    ///
    /// MUST NEVER call `CM_Unregister_Notification` (would deadlock per Microsoft
    /// docs) and MUST remain non-blocking. Uses `SyncSender::try_send`, which is
    /// `Sync` and never blocks.
    unsafe extern "system" fn cm_notify_callback(
        _hnotify: HCMNOTIFICATION,
        context: *const c_void,
        action: CM_NOTIFY_ACTION,
        _event_data: *const CM_NOTIFY_EVENT_DATA,
        _event_data_size: u32,
    ) -> u32 {
        if action != CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL
            && action != CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL
        {
            return ERROR_SUCCESS;
        }

        if !context.is_null() {
            // SAFETY: `context` was created via `Box::into_raw(Box::new(SyncSender<()>))`
            // and remains valid until AFTER `CM_Unregister_Notification` returns.
            // `SyncSender<()>` is `Sync`, so shared immutable access across PnP
            // thread-pool threads is sound.
            let tx = unsafe { &*(context as *const SyncSender<()>) };
            let _ = tx.try_send(());
        }

        ERROR_SUCCESS
    }

    /// RAII guard owning both the `HCMNOTIFICATION` handle and the heap-allocated
    /// callback context (`SyncSender<()>`).
    ///
    /// Unregisters the OS notification FIRST and frees the context ONLY AFTER
    /// `CM_Unregister_Notification` returns, preventing any callback use-after-free.
    pub(super) struct CmNotificationGuard {
        handle: HCMNOTIFICATION,
        context_ptr: *mut SyncSender<()>,
    }

    // SAFETY: `HCMNOTIFICATION` is an opaque kernel notification registration handle
    // with no thread affinity (may be unregistered from any thread outside the PnP
    // callback), and `SyncSender<()>` is `Send + Sync`.
    unsafe impl Send for CmNotificationGuard {}

    impl CmNotificationGuard {
        pub(super) fn register_keyboard_interface(tx: SyncSender<()>) -> Result<Self, String> {
            let mut filter = CM_NOTIFY_FILTER::default();
            filter.cbSize = size_of::<CM_NOTIFY_FILTER>() as u32;
            filter.Flags = 0;
            filter.FilterType = CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE;
            filter.Reserved = 0;
            filter.u.DeviceInterface.ClassGuid = GUID_DEVINTERFACE_KEYBOARD;

            let context_ptr = Box::into_raw(Box::new(tx));
            let mut handle: HCMNOTIFICATION = null_mut();

            // SAFETY: `filter` is fully zero-initialized with valid `cbSize` and
            // `GUID_DEVINTERFACE_KEYBOARD`; `context_ptr` stays valid until after
            // `CM_Unregister_Notification` returns in `unregister_and_close`.
            let cr = unsafe {
                CM_Register_Notification(
                    &filter,
                    context_ptr.cast::<c_void>(),
                    Some(cm_notify_callback),
                    &mut handle,
                )
            };

            if cr != CR_SUCCESS || handle.is_null() {
                // SAFETY: Registration failed, so Windows holds no reference to `context_ptr`.
                unsafe {
                    drop(Box::from_raw(context_ptr));
                }
                return Err(format!(
                    "CM_Register_Notification(GUID_DEVINTERFACE_KEYBOARD) failed with CONFIGRET {cr}"
                ));
            }

            Ok(Self {
                handle,
                context_ptr,
            })
        }

        /// Unregisters `HCMNOTIFICATION` and drops the owned `SyncSender<()>` so
        /// the debouncer wakes immediately with `Disconnected`.
        pub(super) fn unregister_and_close(&mut self) {
            if !self.handle.is_null() {
                // SAFETY: `self.handle` was returned by `CM_Register_Notification`
                // and is never called from inside `cm_notify_callback`.
                // `CM_Unregister_Notification` waits for any active callback to finish.
                unsafe {
                    CM_Unregister_Notification(self.handle);
                }
                self.handle = null_mut();
            }
            if !self.context_ptr.is_null() {
                // SAFETY: `CM_Unregister_Notification` has returned, guaranteeing no
                // callback holds or will ever dereference `context_ptr`.
                unsafe {
                    drop(Box::from_raw(self.context_ptr));
                }
                self.context_ptr = null_mut();
            }
        }
    }

    impl Drop for CmNotificationGuard {
        fn drop(&mut self) {
            self.unregister_and_close();
        }
    }

    /// Combined RAII handle keeping the Win32 notification and debouncer thread
    /// alive for the exact lifetime of the Iced subscription stream.
    pub(super) struct HotplugWatcher {
        cm_guard: CmNotificationGuard,
        debouncer_thread: Option<JoinHandle<()>>,
    }

    impl Drop for HotplugWatcher {
        fn drop(&mut self) {
            // Unregister CM notification and drop `SyncSender` FIRST so the
            // debouncer thread wakes immediately before `join()`.
            self.cm_guard.unregister_and_close();
            if let Some(handle) = self.debouncer_thread.take() {
                let _ = handle.join();
            }
        }
    }

    pub(super) fn start_hotplug_watcher() -> Result<(UnboundedReceiver<()>, HotplugWatcher), String>
    {
        let (raw_tx, raw_rx) = mpsc::sync_channel::<()>(RAW_TICK_CHANNEL_CAPACITY);
        let cm_guard = CmNotificationGuard::register_keyboard_interface(raw_tx)?;
        let (debounced_tx, debounced_rx) = async_mpsc::unbounded::<()>();

        let debouncer_thread = thread::Builder::new()
            .name("keyguard-hotplug-debounce".to_string())
            .spawn(move || {
                run_debouncer(&raw_rx, HOTPLUG_DEBOUNCE_WINDOW, || {
                    debounced_tx.unbounded_send(()).is_ok()
                });
            })
            .map_err(|err| format!("Failed to spawn hotplug debounce thread: {err}"))?;

        Ok((
            debounced_rx,
            HotplugWatcher {
                cm_guard,
                debouncer_thread: Some(debouncer_thread),
            },
        ))
    }
}

#[cfg(windows)]
fn hotplug_stream() -> impl Stream<Item = ()> {
    iced::stream::channel(16, async |mut output| {
        let Ok((mut debounced_rx, _watcher)) = win32::start_hotplug_watcher() else {
            iced::futures::future::pending::<()>().await;
            return;
        };

        while let Some(()) = debounced_rx.next().await {
            if output.send(()).await.is_err() {
                break;
            }
        }
    })
}

#[cfg(not(windows))]
fn hotplug_stream() -> impl Stream<Item = ()> {
    iced::stream::channel(1, async |_output| {
        iced::futures::future::pending::<()>().await;
    })
}

/// Returns an Iced [`Subscription`] emitting `()` whenever keyboard device
/// interfaces arrive or are removed, debounced over a 250ms quiet window.
///
/// Automatically unregisters `CM_Register_Notification` and joins the debouncer
/// thread when the subscription stream is dropped.
pub fn hotplug_subscription() -> Subscription<()> {
    Subscription::run(hotplug_stream)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Instant;

    #[test]
    fn test_debouncer_collapses_burst_and_emits_separate_windows() {
        let (tx, rx) = mpsc::sync_channel::<()>(64);
        let (out_tx, out_rx) = mpsc::channel::<Instant>();

        let handle = thread::spawn(move || {
            run_debouncer(&rx, Duration::from_millis(100), || {
                out_tx.send(Instant::now()).is_ok()
            });
        });

        // Burst 1: 5 rapid signals inside the 100ms quiet window -> exactly 1 emission
        // (100ms window with 10ms sleeps gives wide margin over Windows' 15.6ms timer tick).
        for _ in 0..5 {
            tx.try_send(()).unwrap();
            thread::sleep(Duration::from_millis(10));
        }

        let first = out_rx
            .recv_timeout(Duration::from_millis(600))
            .expect("expected first debounced emission");

        // Ensure no duplicate second emission from burst 1
        assert!(
            out_rx.recv_timeout(Duration::from_millis(150)).is_err(),
            "burst 1 should collapse into a single debounced tick"
        );

        // Burst 2: single event after quiet window -> second emission
        tx.try_send(()).unwrap();
        let second = out_rx
            .recv_timeout(Duration::from_millis(600))
            .expect("expected second debounced emission");
        assert!(second > first);

        // Drop sender -> debouncer must exit promptly
        drop(tx);
        handle.join().expect("debouncer thread should exit cleanly");
    }

    #[test]
    fn test_debouncer_exits_immediately_on_disconnect_mid_burst() {
        let (tx, rx) = mpsc::sync_channel::<()>(16);
        let (out_tx, out_rx) = mpsc::channel::<()>();

        let handle = thread::spawn(move || {
            run_debouncer(&rx, Duration::from_secs(5), || out_tx.send(()).is_ok());
        });

        tx.try_send(()).unwrap();
        thread::sleep(Duration::from_millis(15));

        let start = Instant::now();
        drop(tx);
        handle.join().expect("debouncer must exit on disconnect");

        assert!(
            start.elapsed() < Duration::from_millis(500),
            "debouncer took too long to exit on disconnect: {:?}",
            start.elapsed()
        );
        assert!(
            out_rx.try_recv().is_err(),
            "disconnecting mid-burst must not emit a spurious trailing tick"
        );
    }

    #[test]
    fn test_debouncer_stops_when_downstream_closes() {
        let (tx, rx) = mpsc::sync_channel::<()>(16);
        let handle = thread::spawn(move || {
            run_debouncer(&rx, Duration::from_millis(15), || false);
        });

        tx.try_send(()).unwrap();
        handle
            .join()
            .expect("debouncer thread must stop once callback returns false");
    }

    #[cfg(windows)]
    #[test]
    fn test_cm_hotplug_watcher_registers_and_unregisters_cleanly() {
        assert_eq!(win32::GUID_DEVINTERFACE_KEYBOARD.data1, 0x884B_96C3);
        assert_eq!(win32::GUID_DEVINTERFACE_KEYBOARD.data2, 0x56EF);
        assert_eq!(win32::GUID_DEVINTERFACE_KEYBOARD.data3, 0x11D1);
        assert_eq!(
            win32::GUID_DEVINTERFACE_KEYBOARD.data4,
            [0xBC, 0x8C, 0x00, 0xA0, 0xC9, 0x14, 0x05, 0xDD]
        );

        let sub = hotplug_subscription();
        assert_eq!(sub.units(), 1);

        let (_rx, watcher) = win32::start_hotplug_watcher()
            .expect("CM_Register_Notification for GUID_DEVINTERFACE_KEYBOARD must succeed");

        let start = Instant::now();
        drop(watcher);
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "HotplugWatcher drop must unregister and join promptly without deadlocking"
        );
    }
}
