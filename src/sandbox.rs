//! Operating system guards: limits for worker processes and safe DLL loading.
use std::process::Child;

/// Most memory one worker may use; a decompression bomb dies here.
#[cfg(windows)]
const MAX_WORKER_MEMORY: usize = 1536 * 1024 * 1024;

/// Puts a worker in a job that caps its memory and ends it when the app exits.
/// Best effort: if Windows refuses, the worker still has the timeout.
#[cfg(windows)]
pub fn confine(child: &Child) {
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
        unsafe {
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            );
        }
        job as usize
    });
    if job != 0 {
        // SAFETY: both handles are open; `child` outlives the call.
        unsafe { AssignProcessToJobObject(job as _, child.as_raw_handle()) };
    }
}

/// Loads OpenGL from System32 before the window library asks for it by name,
/// so an `opengl32.dll` planted next to the `.exe` is never picked up.
#[cfg(windows)]
pub fn preload_system_libraries() {
    use windows_sys::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};

    let name: Vec<u16> = "opengl32.dll\0".encode_utf16().collect();
    // SAFETY: `name` is a NUL terminated UTF-16 string; the handle argument is
    // reserved and must be null.
    unsafe {
        LoadLibraryExW(
            name.as_ptr(),
            std::ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        );
    }
}

#[cfg(not(windows))]
pub fn confine(_child: &Child) {}

#[cfg(not(windows))]
pub fn preload_system_libraries() {}
