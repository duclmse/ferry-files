//! The daemon's own memory, as the operating system counts it against the
//! process: what Activity Monitor, Task Manager or `top` show for it.

/// The memory the process holds now and the most it has held, in bytes; 0
/// for what the system does not tell. macOS: the physical footprint (what
/// `footprint` and Activity Monitor show), which counts memory written to
/// even once paged out or compressed. Windows: private bytes and their peak.
/// Linux: resident memory and its high-water mark.
pub fn process_memory() -> (u64, u64) {
    imp::process_memory()
}

#[cfg(target_os = "macos")]
mod imp {
    pub fn process_memory() -> (u64, u64) {
        let mut info = std::mem::MaybeUninit::<libc::rusage_info_v4>::zeroed();
        // SAFETY: the buffer is a rusage_info_v4, the flavor asked for, and
        // is only read once the call says it filled it.
        let filled = unsafe {
            libc::proc_pid_rusage(
                std::process::id() as libc::c_int,
                libc::RUSAGE_INFO_V4,
                info.as_mut_ptr().cast(),
            )
        } == 0;
        if !filled {
            return (0, 0);
        }
        // SAFETY: filled by the call above.
        let info = unsafe { info.assume_init() };
        (info.ri_phys_footprint, info.ri_lifetime_max_phys_footprint)
    }
}

#[cfg(target_os = "linux")]
mod imp {
    pub fn process_memory() -> (u64, u64) {
        let Ok(status) = std::fs::read_to_string("/proc/self/status") else {
            return (0, 0);
        };
        (field(&status, "VmRSS:"), field(&status, "VmHWM:"))
    }

    /// A `/proc/self/status` line's value, given in kB, in bytes.
    fn field(status: &str, key: &str) -> u64 {
        status
            .lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|v| v.trim().trim_end_matches("kB").trim().parse::<u64>().ok())
            .map_or(0, |kb| kb * 1024)
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn reads_kilobytes_as_bytes() {
            let s = "Name:\tfsd\nVmHWM:\t  2048 kB\nVmRSS:\t  1024 kB\n";
            assert_eq!(super::field(s, "VmRSS:"), 1024 * 1024);
            assert_eq!(super::field(s, "VmHWM:"), 2048 * 1024);
            assert_eq!(super::field(s, "VmSwap:"), 0);
        }
    }
}

#[cfg(windows)]
mod imp {
    use windows::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows::Win32::System::Threading::GetCurrentProcess;

    pub fn process_memory() -> (u64, u64) {
        let mut c = PROCESS_MEMORY_COUNTERS_EX {
            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            ..Default::default()
        };
        // SAFETY: `c` is a PROCESS_MEMORY_COUNTERS_EX and `cb` says so; the
        // current process's pseudo-handle needs no closing.
        let ok = unsafe {
            GetProcessMemoryInfo(
                GetCurrentProcess(),
                (&mut c as *mut PROCESS_MEMORY_COUNTERS_EX).cast::<PROCESS_MEMORY_COUNTERS>(),
                c.cb,
            )
        };
        match ok {
            Ok(()) => (c.PrivateUsage as u64, c.PeakPagefileUsage as u64),
            Err(_) => (0, 0),
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
mod imp {
    pub fn process_memory() -> (u64, u64) {
        (0, 0)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    fn the_process_holds_some_memory() {
        let (now, peak) = super::process_memory();
        assert!(now > 0);
        assert!(peak >= now / 2, "{now} {peak}");
    }
}
