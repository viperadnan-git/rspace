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

#[cfg(windows)]
pub(crate) fn is_running(pid: u32) -> bool {
    tasklist_row(pid).is_some()
}

/// True if `pid`'s command line contains every `needle` (case-insensitive) —
/// used to confirm a pid is still the rclone process we think it is, never a
/// recycled one, before terminating it.
#[cfg(unix)]
pub(crate) fn cmdline_contains(pid: u32, needles: &[&str]) -> bool {
    let Ok(out) = std::process::Command::new("ps").args(["-p", &pid.to_string(), "-o", "args="]).output() else {
        return false;
    };
    let cmd = String::from_utf8_lossy(&out.stdout).to_lowercase();
    needles.iter().all(|n| cmd.contains(&n.to_lowercase()))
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

#[cfg(windows)]
pub(crate) fn cmdline_contains(pid: u32, needles: &[&str]) -> bool {
    let Some(row) = tasklist_row(pid) else {
        return false;
    };
    let row = row.to_lowercase();
    needles.iter().all(|n| row.contains(&n.to_lowercase()))
}

/// `pid`'s CSV row from `tasklist`, or `None` if no such process. With no
/// match tasklist still exits 0 and prints an `INFO:` line, so the row is
/// matched on its PID field rather than trusting any output.
#[cfg(windows)]
fn tasklist_row(pid: u32) -> Option<String> {
    let out = command("tasklist").args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"]).output().ok()?;
    let pid = pid.to_string();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find(|row| row.split("\",\"").nth(1) == Some(pid.as_str()))
        .map(str::to_owned)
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
