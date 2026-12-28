//! A limit on the memory of the window's own process. What is shown can be anyone's, and a
//! picture can be made that takes all the memory there is when it is drawn. The window ends
//! then, before the machine is slow or the daemon has none left.
use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_BREAKAWAY_OK, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
    JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// The most memory that the process can have committed. Measured on 2026-12-28 at 3840x2160:
/// 1.1 GB at the most with three pages of pictures of 33 million pixels while the window was
/// resized all the time, 3.3 GB with ten panes, and 4.8 GB for a moment as these
/// ten were attached, three of them pages of photos of 100 million pixels that were all read at
/// once. At rest it was 0.4 GB, also after hundreds of resizes: what the graphics driver leaks
/// with them is not the process's.
const MOST: usize = 8 << 30;

/// Limit this process, and none that it starts. The daemon and the shells are to have what
/// they need, and to outlive the window.
pub(crate) fn limit() -> std::io::Result<()> {
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    // What it starts is in no job of this one. The daemon is started out of every job, also
    // of one that the window was started in, which every job on the way has to allow.
    limits.BasicLimitInformation.LimitFlags =
        JOB_OBJECT_LIMIT_PROCESS_MEMORY | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
    limits.ProcessMemoryLimit = MOST;
    let done = |done: i32| if done == 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) };
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let size = size_of_val(&limits) as u32;
        let limited = done(SetInformationJobObject(job, JobObjectExtendedLimitInformation, (&raw const limits).cast(), size))
            .and_then(|()| done(AssignProcessToJobObject(job, GetCurrentProcess())));
        // The job is there for as long as the process is in it.
        CloseHandle(job);
        limited
    }
}
