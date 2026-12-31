//! Process memory telemetry and OS working-set trimming helpers.

use windows::Win32::System::ProcessStatus::{
    EmptyWorkingSet, GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::Threading::GetCurrentProcess;

/// Snapshot of current process physical & commit memory usage in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProcessMemoryStats {
    pub working_set_bytes: u64,
    pub peak_working_set_bytes: u64,
    pub private_bytes: u64,
}

impl ProcessMemoryStats {
    pub fn working_set_mb(self) -> f64 {
        self.working_set_bytes as f64 / (1024.0 * 1024.0)
    }

    pub fn private_mb(self) -> f64 {
        self.private_bytes as f64 / (1024.0 * 1024.0)
    }
}

/// Queries live Windows Working Set and Private Bytes (`PrivateUsage`) for the current process.
pub fn query_process_memory() -> Option<ProcessMemoryStats> {
    let mut counters = PROCESS_MEMORY_COUNTERS_EX::default();
    let cb = u32::try_from(size_of::<PROCESS_MEMORY_COUNTERS_EX>()).ok()?;
    counters.cb = cb;
    // SAFETY: `GetCurrentProcess` returns a pseudo-handle needing no close, and `counters`
    // is properly sized with `cb = sizeof(PROCESS_MEMORY_COUNTERS_EX)`.
    let ok = unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&raw mut counters).cast(),
            cb,
        )
    }
    .is_ok();
    if !ok {
        return None;
    }
    Some(ProcessMemoryStats {
        working_set_bytes: u64::try_from(counters.WorkingSetSize).unwrap_or(0),
        peak_working_set_bytes: u64::try_from(counters.PeakWorkingSetSize).unwrap_or(0),
        private_bytes: u64::try_from(counters.PrivateUsage).unwrap_or(0),
    })
}

/// Advises Windows to trim clean pages from the current process working set after heavy
/// model or UI teardown so idle footprint drops immediately.
pub fn trim_working_set() -> bool {
    // SAFETY: `EmptyWorkingSet` is safe on the current process pseudo-handle.
    unsafe { EmptyWorkingSet(GetCurrentProcess()) }.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_query_and_trim_work_on_windows() {
        let stats = query_process_memory().expect("GetProcessMemoryInfo succeeds");
        assert!(stats.working_set_bytes > 0);
        assert!(stats.private_bytes > 0);
        assert!(trim_working_set());
    }
}
