//! Cross-platform process control for the daemon: identifying and terminating
//! an orphaned `rclone rcd` left by a crash.

/// `CREATE_NO_WINDOW`: rspace has no console, so Windows would open one for each
/// console program it runs.
#[cfg(windows)]
pub(crate) const NO_WINDOW: u32 = 0x0800_0000;

/// A command that runs without a console window.
pub(crate) fn command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    #[cfg_attr(not(windows), expect(unused_mut))]
    let mut cmd = std::process::Command::new(program);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, NO_WINDOW);
    cmd
}

/// TERM then (after a grace period) KILL the process.
#[cfg(unix)]
pub(crate) fn terminate(pid: u32) {
    let pid = pid.to_string();
    kill("-TERM", &pid);
    std::thread::sleep(std::time::Duration::from_millis(500));
    if is_alive(&pid) {
        kill("-KILL", &pid);
    }
}

#[cfg(unix)]
fn is_alive(pid: &str) -> bool {
    kill("-0", pid)
}

/// Run `kill <signal> <pid>`; true if it succeeded. Its stderr is discarded: a
/// pid that has already exited ("No such process") is an expected answer here.
#[cfg(unix)]
fn kill(signal: &str, pid: &str) -> bool {
    std::process::Command::new("kill")
        .args([signal, pid])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Whether `pid` is a running process. Used to tell a crashed run's leftovers
/// from a live sibling instance's.
#[cfg(unix)]
pub(crate) fn is_running(pid: u32) -> bool {
    is_alive(&pid.to_string())
}

/// A process that can't be queried counts as running: taking a live instance for a
/// crashed one would kill its daemon.
#[cfg(windows)]
pub(crate) fn is_running(pid: u32) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{ERROR_INVALID_PARAMETER, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::WaitForSingleObject;

    match open(pid) {
        // An exited process can still be opened while someone holds a handle to it.
        // SAFETY: the handle is open for the call.
        Ok(process) => unsafe { WaitForSingleObject(process.as_raw_handle(), 0) != WAIT_OBJECT_0 },
        // What `OpenProcess` answers for a pid no process has.
        Err(e) => e.raw_os_error() != Some(ERROR_INVALID_PARAMETER as i32),
    }
}

#[cfg(windows)]
fn open(pid: u32) -> std::io::Result<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE};

    // SAFETY: a non-null result is a handle we own.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, 0, pid);
        if handle.is_null() { Err(std::io::Error::last_os_error()) } else { Ok(OwnedHandle::from_raw_handle(handle)) }
    }
}

/// Whether `pid`, read from `pidfile`, is still the daemon and not a process that
/// got its pid since.
#[cfg(unix)]
pub(crate) fn is_daemon(pid: u32, _pidfile: &std::fs::Metadata) -> bool {
    let Ok(out) = std::process::Command::new("ps").args(["-p", &pid.to_string(), "-o", "args="]).output() else {
        return false;
    };
    let cmd = String::from_utf8_lossy(&out.stdout).to_lowercase();
    cmd.contains("rclone") && cmd.contains("rcd")
}

/// A process that got the pid since started after `pidfile` was written.
#[cfg(windows)]
pub(crate) fn is_daemon(pid: u32, pidfile: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;

    // 2 s in 100 ns ticks: how much coarser file times can be than process times (FAT).
    const SLACK: u64 = 20_000_000;
    image_and_start(pid).is_some_and(|(image, started)| {
        let name = image.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        name.starts_with("rclone") && started <= pidfile.last_write_time() + SLACK
    })
}

/// The path of `pid`'s executable, and when it started in `FILETIME` ticks.
#[cfg(windows)]
fn image_and_start(pid: u32) -> Option<(std::path::PathBuf, u64)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetProcessTimes, PROCESS_NAME_WIN32, QueryFullProcessImageNameW};

    let process = open(pid).ok()?;
    let mut image = [0u16; 1024];
    let mut len = image.len() as u32;
    let [mut created, mut exited, mut kernel, mut user] = [FILETIME::default(); 4];
    // SAFETY: the handle is open for both calls, and `len` is the buffer's size.
    let ok = unsafe {
        let handle = process.as_raw_handle();
        QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, image.as_mut_ptr(), &mut len) != 0
            && GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) != 0
    };
    if !ok {
        return None;
    }
    let started = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
    Some((String::from_utf16_lossy(&image[..len as usize]).into(), started))
}

/// SIGKILL every process left in `pid`'s group (it led one: see `Launch`).
#[cfg(unix)]
pub(crate) fn kill_group(pid: u32) {
    std::process::Command::new("kill")
        .args(["-KILL", "--", &format!("-{pid}")])
        .stderr(std::process::Stdio::null())
        .status()
        .ok();
}

#[cfg(windows)]
pub(crate) fn terminate(pid: u32) {
    let _ = command("taskkill").args(["/PID", &pid.to_string(), "/T", "/F"]).status();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_running_tells_live_from_dead() {
        assert!(is_running(std::process::id()));
        assert!(!is_running(u32::MAX - 1));
    }
}
