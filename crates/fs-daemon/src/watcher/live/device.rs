//! Lets go of a volume when Windows asks for it.
//!
//! An open watch handle stops a USB drive from being ejected ("this device
//! is in use") and a volume from being locked (by chkdsk, format, or
//! BitLocker). Each source registers its handle for device events: when
//! Windows asks to remove or lock the volume, the source closes its handles
//! and waits; when the removal or lock fails or the lock ends, it opens them
//! again and has the changes made meanwhile found. After a removal it tries
//! to open the root every few seconds, as for any root that went away.

#![cfg_attr(not(windows), allow(dead_code))]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

/// How long Windows is kept waiting for a source to close its handles. Past
/// it the removal or lock goes ahead and fails on the open handle, as it did
/// before sources listened.
const RELEASE_WAIT: Duration = Duration::from_secs(5);

/// How often a released source checks for shutdown.
const STOP_CHECK: Duration = Duration::from_millis(200);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    Open,
    /// Windows asked; the source hasn't closed its handles yet.
    Asked,
    Released,
    /// The removal or lock failed, or the lock ended.
    Resumed,
    Gone,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Event {
    Release,
    Resume,
    Gone,
}

/// What a released source does next.
#[derive(PartialEq, Eq, Debug)]
pub(super) enum After {
    Reopen,
    /// The device was removed: open the root again when it returns.
    Gone,
    Stop,
}

/// One registered handle's state, shared by the source and the callback.
pub(super) struct Shared {
    phase: Mutex<Phase>,
    cv: Condvar,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            phase: Mutex::new(Phase::Open),
            cv: Condvar::new(),
        }
    }
}

impl Shared {
    fn phase(&self) -> std::sync::MutexGuard<'_, Phase> {
        self.phase.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// From the device callback. A release waits, at most [`RELEASE_WAIT`],
    /// for the source to close its handles, since Windows goes on as soon
    /// as the callback returns.
    pub(super) fn on(&self, event: Event) {
        let mut phase = self.phase();
        match event {
            Event::Release => {
                if matches!(*phase, Phase::Open | Phase::Resumed) {
                    *phase = Phase::Asked;
                    self.cv.notify_all();
                    let _ = self
                        .cv
                        .wait_timeout_while(phase, RELEASE_WAIT, |p| *p == Phase::Asked);
                }
            }
            Event::Resume => {
                if matches!(*phase, Phase::Asked | Phase::Released) {
                    *phase = Phase::Resumed;
                    self.cv.notify_all();
                }
            }
            Event::Gone => {
                *phase = Phase::Gone;
                self.cv.notify_all();
            }
        }
    }

    /// Whether the source is to close its handles.
    pub(super) fn asked(&self) -> bool {
        matches!(*self.phase(), Phase::Asked | Phase::Gone)
    }

    /// The source closed its handles: lets the callback return, then waits
    /// until the volume can be opened again, it's gone, or `stop`.
    pub(super) fn released(&self, stop: &AtomicBool) -> After {
        let mut phase = self.phase();
        if *phase == Phase::Asked {
            *phase = Phase::Released;
            self.cv.notify_all();
        }
        loop {
            match *phase {
                Phase::Resumed | Phase::Open => return After::Reopen,
                Phase::Gone => return After::Gone,
                Phase::Asked | Phase::Released => {}
            }
            if stop.load(Ordering::Relaxed) {
                return After::Stop;
            }
            phase = self
                .cv
                .wait_timeout(phase, STOP_CHECK)
                .map_or_else(|e| e.into_inner().0, |(p, _)| p);
        }
    }
}

#[cfg(windows)]
pub(super) use imp::Guard;

#[cfg(windows)]
mod imp {
    use std::sync::Arc;

    use windows::core::GUID;
    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        CM_Register_Notification, CM_Unregister_Notification, CM_NOTIFY_ACTION,
        CM_NOTIFY_ACTION_DEVICECUSTOMEVENT, CM_NOTIFY_ACTION_DEVICEQUERYREMOVE,
        CM_NOTIFY_ACTION_DEVICEQUERYREMOVEFAILED, CM_NOTIFY_ACTION_DEVICEREMOVECOMPLETE,
        CM_NOTIFY_ACTION_DEVICEREMOVEPENDING, CM_NOTIFY_EVENT_DATA, CM_NOTIFY_FILTER,
        CM_NOTIFY_FILTER_0_1, CM_NOTIFY_FILTER_TYPE_DEVICEHANDLE, CR_SUCCESS, HCMNOTIFICATION,
    };
    use windows::Win32::Foundation::HANDLE;

    use super::{After, Event, Shared};

    // From ioevent.h.
    const GUID_IO_VOLUME_LOCK: GUID = GUID::from_u128(0x50708874_c9af_11d1_8fef_00a0c9a06d32);
    const GUID_IO_VOLUME_LOCK_FAILED: GUID =
        GUID::from_u128(0xae2eed10_0ba8_11d2_8ffb_00a0c9a06d32);
    const GUID_IO_VOLUME_UNLOCK: GUID = GUID::from_u128(0x9a8c3d68_d0cb_11d1_8fef_00a0c9a06d32);
    const GUID_IO_VOLUME_DISMOUNT: GUID = GUID::from_u128(0xd16a55e8_1059_11d2_8ffd_00a0c9a06d32);
    const GUID_IO_VOLUME_DISMOUNT_FAILED: GUID =
        GUID::from_u128(0xe3c5b178_105d_11d2_8ffd_00a0c9a06d32);

    /// A handle's registration for device events. Dropping it unregisters,
    /// which waits for a callback in progress; drop it only after
    /// [`Guard::released`], or a release would wait [`super::RELEASE_WAIT`].
    pub(in crate::watcher::live) struct Guard {
        shared: Arc<Shared>,
        notify: HCMNOTIFICATION,
    }

    // SAFETY: the registration may be ended from any thread.
    unsafe impl Send for Guard {}

    impl Guard {
        /// Registers `handle`; `None` (logged) when Windows refuses, and the
        /// source then holds its handle as before.
        pub(in crate::watcher::live) fn watch(handle: HANDLE, what: &str) -> Option<Self> {
            let shared = Arc::new(Shared::default());
            let mut filter = CM_NOTIFY_FILTER {
                cbSize: size_of::<CM_NOTIFY_FILTER>() as u32,
                FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEHANDLE,
                ..Default::default()
            };
            filter.u.DeviceHandle = CM_NOTIFY_FILTER_0_1 { hTarget: handle };
            let mut notify = HCMNOTIFICATION::default();
            // SAFETY: `filter` is valid for the call; the context points into
            // `shared`, which this guard keeps alive until it unregisters,
            // and unregistering waits for callbacks in progress.
            let r = unsafe {
                CM_Register_Notification(
                    &filter,
                    Some(Arc::as_ptr(&shared).cast()),
                    Some(callback),
                    &mut notify,
                )
            };
            if r != CR_SUCCESS {
                tracing::debug!("device events for {what}: CONFIGRET {}", r.0);
                return None;
            }
            Some(Self { shared, notify })
        }

        pub(in crate::watcher::live) fn asked(&self) -> bool {
            self.shared.asked()
        }

        pub(in crate::watcher::live) fn released(
            &self,
            stop: &std::sync::atomic::AtomicBool,
        ) -> After {
            self.shared.released(stop)
        }
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            // SAFETY: `notify` came from a successful registration and is
            // ended only here.
            unsafe {
                let _ = CM_Unregister_Notification(self.notify);
            }
        }
    }

    unsafe extern "system" fn callback(
        _: HCMNOTIFICATION,
        context: *const core::ffi::c_void,
        action: CM_NOTIFY_ACTION,
        data: *const CM_NOTIFY_EVENT_DATA,
        size: u32,
    ) -> u32 {
        // SAFETY: the context is the `Shared` its guard keeps alive while
        // registered.
        let shared = unsafe { &*context.cast::<Shared>() };
        let event = match action {
            CM_NOTIFY_ACTION_DEVICEQUERYREMOVE => Some(Event::Release),
            CM_NOTIFY_ACTION_DEVICEQUERYREMOVEFAILED => Some(Event::Resume),
            CM_NOTIFY_ACTION_DEVICEREMOVEPENDING | CM_NOTIFY_ACTION_DEVICEREMOVECOMPLETE => {
                Some(Event::Gone)
            }
            CM_NOTIFY_ACTION_DEVICECUSTOMEVENT
                if !data.is_null() && size as usize >= size_of::<CM_NOTIFY_EVENT_DATA>() =>
            {
                // SAFETY: a handle filter's custom event carries the
                // DeviceHandle member, and `size` covers it.
                let guid = unsafe { (*data).u.DeviceHandle.EventGuid };
                match guid {
                    GUID_IO_VOLUME_LOCK | GUID_IO_VOLUME_DISMOUNT => Some(Event::Release),
                    GUID_IO_VOLUME_LOCK_FAILED
                    | GUID_IO_VOLUME_UNLOCK
                    | GUID_IO_VOLUME_DISMOUNT_FAILED => Some(Event::Resume),
                    _ => None,
                }
            }
            _ => None,
        };
        if let Some(event) = event {
            shared.on(event);
        }
        0
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    #[test]
    fn a_release_waits_for_the_source_and_a_failed_removal_reopens() {
        let shared = Arc::new(Shared::default());
        let stop = AtomicBool::new(false);
        let windows = {
            let s = Arc::clone(&shared);
            std::thread::spawn(move || {
                let started = std::time::Instant::now();
                s.on(Event::Release);
                started.elapsed()
            })
        };
        while !shared.asked() {
            std::thread::yield_now();
        }
        let source = {
            let s = Arc::clone(&shared);
            std::thread::spawn(move || s.released(&AtomicBool::new(false)))
        };
        // The callback returned once the source released, well before the
        // time limit.
        assert!(windows.join().unwrap() < RELEASE_WAIT);
        shared.on(Event::Resume);
        assert_eq!(source.join().unwrap(), After::Reopen);
        assert!(!shared.asked());
        assert_eq!(shared.released(&stop), After::Reopen);
    }

    #[test]
    fn a_removal_is_gone_and_a_stop_ends_the_wait() {
        let shared = Shared::default();
        shared.on(Event::Gone);
        assert!(shared.asked());
        assert_eq!(shared.released(&AtomicBool::new(false)), After::Gone);

        let shared = Arc::new(Shared::default());
        *shared.phase() = Phase::Asked;
        assert_eq!(shared.released(&AtomicBool::new(true)), After::Stop);
    }

    #[test]
    fn a_resume_without_a_release_changes_nothing() {
        let shared = Shared::default();
        shared.on(Event::Resume);
        assert!(!shared.asked());
    }
}
