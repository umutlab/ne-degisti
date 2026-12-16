//! Operating system guards: limits for worker processes and safe DLL loading.
use std::process::Child;

/// Most memory one worker may use; a decompression bomb dies here.
#[cfg(windows)]
const MAX_WORKER_MEMORY: usize = 1536 * 1024 * 1024;

/// Puts a worker in a job that caps its memory and ends it when the app exits.
/// Returns false if Windows refused, so that the worker is not left unlimited.
#[cfg(windows)]
#[must_use]
pub fn confine(child: &Child) -> bool {
    use std::os::windows::io::AsRawHandle;
    use std::sync::OnceLock;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOB_OBJECT_LIMIT_PROCESS_MEMORY, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectExtendedLimitInformation, SetInformationJobObject,
    };

    // Kept open for the life of the app: closing it is what kills the workers.
    static JOB: OnceLock<usize> = OnceLock::new();
    let job = *JOB.get_or_init(|| {
        // SAFETY: null attributes and name ask for a private, unnamed job.
        let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if job.is_null() {
            return 0;
        }
        // SAFETY: the structure is plain data for which all zeroes is valid.
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        limits.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_PROCESS_MEMORY | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        limits.ProcessMemoryLimit = MAX_WORKER_MEMORY;
        // SAFETY: pointer and length describe `limits`, alive during the call.
        let limited = unsafe {
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            )
        };
        if limited == 0 { 0 } else { job as usize }
    });
    // SAFETY: both handles are open; `child` outlives the call.
    job != 0 && unsafe { AssignProcessToJobObject(job as _, child.as_raw_handle()) } != 0
}

/// Makes later loads by bare name (graphics fallbacks and the like) search
/// System32 only. The imports of the `.exe` itself are covered at link time.
#[cfg(windows)]
pub fn restrict_dll_search() {
    use windows_sys::Win32::System::LibraryLoader::{
        LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
    };

    // SAFETY: takes only a flag and changes this process's search order.
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
}

#[cfg(not(windows))]
pub fn confine(_child: &Child) -> bool {
    true
}

#[cfg(not(windows))]
pub fn restrict_dll_search() {}
