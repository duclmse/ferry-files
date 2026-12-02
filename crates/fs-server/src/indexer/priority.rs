//! Lower priority for a thread doing a rescan, so the computer's own work
//! comes first.

/// While held, the current thread runs in Windows' background mode (very
/// low I/O priority and low memory priority) with power throttling (EcoQoS),
/// so a rescan neither slows the disk for other programs nor keeps the CPU at
/// full speed. Dropping it restores the thread, which matters on pool
/// threads that go on to answer searches. Only the thread that made it is
/// affected, never the whole process, as fsd also serves searches. Elsewhere
/// it does nothing.
pub struct Background {
    #[cfg(windows)]
    on: bool,
    /// Not `Send`: it must be dropped on the thread it changed.
    _thread: std::marker::PhantomData<*const ()>,
}

impl Background {
    #[cfg(windows)]
    pub fn begin() -> Self {
        use windows::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN,
        };
        // SAFETY: the pseudo handle of the current thread needs no closing.
        let on = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) }
            .inspect_err(|e| tracing::debug!("background mode: {e}"))
            .is_ok();
        throttle(true);
        Self {
            on,
            _thread: std::marker::PhantomData,
        }
    }

    #[cfg(not(windows))]
    pub fn begin() -> Self {
        Self {
            _thread: std::marker::PhantomData,
        }
    }
}

/// Sets this thread's execution speed to throttled (`true`) or back to the
/// system's choice.
#[cfg(windows)]
fn throttle(on: bool) {
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadInformation, ThreadPowerThrottling,
        THREAD_POWER_THROTTLING_CURRENT_VERSION, THREAD_POWER_THROTTLING_EXECUTION_SPEED,
        THREAD_POWER_THROTTLING_STATE,
    };
    let state = THREAD_POWER_THROTTLING_STATE {
        Version: THREAD_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: if on {
            THREAD_POWER_THROTTLING_EXECUTION_SPEED
        } else {
            0
        },
        StateMask: if on {
            THREAD_POWER_THROTTLING_EXECUTION_SPEED
        } else {
            0
        },
    };
    // SAFETY: `state` is valid for the size passed; the pseudo handle of the
    // current thread needs no closing. Before Windows 10 1709 this fails,
    // which only leaves the speed as it was.
    let _ = unsafe {
        SetThreadInformation(
            GetCurrentThread(),
            ThreadPowerThrottling,
            (&raw const state).cast(),
            size_of::<THREAD_POWER_THROTTLING_STATE>() as u32,
        )
    };
}

#[cfg(windows)]
impl Drop for Background {
    fn drop(&mut self) {
        use windows::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_END,
        };
        throttle(false);
        if self.on {
            // SAFETY: as in `begin`, and on the same thread.
            let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END) };
        }
    }
}
