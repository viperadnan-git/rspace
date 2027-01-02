use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use thiserror::Error;
use tokio::process::{Child, Command};
use tokio::sync::Mutex;
use tokio::time::{Instant, sleep};

use crate::client::RcClient;

pub type SharedDaemon = Arc<Mutex<Daemon>>;

#[derive(Debug, Error)]
pub enum DaemonError {
    #[error("spawn rclone rcd: {0}")]
    Spawn(std::io::Error),
    #[error("no free loopback port: {0}")]
    Port(std::io::Error),
    #[error("write pid file: {0}")]
    PidFile(std::io::Error),
    #[error("daemon did not become healthy within {0:?}")]
    Unhealthy(Duration),
}

/// A running `rclone rcd` instance bound to loopback with token auth.
///
/// Leak-proof via `kill_on_drop` (normal exit/unwind), [`Daemon::shutdown`]
/// (graceful quit), signal cleanup, and a pid file [`reap_orphan`]ed on the next
/// launch after a hard crash.
pub struct Daemon {
    child: Child,
    client: RcClient,
    pidfile: PathBuf,
    /// How rclone is launched, kept current so a restart carries it over.
    pub(crate) launch: Launch,
    /// The transfer bandwidth limit (rclone spec); `None` is unlimited.
    pub(crate) bwlimit: Option<String>,
    /// Set by [`Daemon::shutdown`]: an exit after it is not a crash.
    stopped: bool,
}

impl Daemon {
    /// Spawn `rclone rcd` on a free loopback port with random credentials,
    /// limiting transfers to `bwlimit` (rclone spec) if set. `config` is the
    /// rclone config file; `None` leaves it to rclone.
    ///
    /// Reaps any orphan recorded in `pidfile` first, then writes this daemon's
    /// pid there and waits until it answers `rc/noop`.
    pub async fn start(
        rclone: PathBuf,
        pidfile: PathBuf,
        log_file: PathBuf,
        bwlimit: Option<String>,
        config: Option<PathBuf>,
    ) -> Result<Self, DaemonError> {
        reap_orphan(&pidfile);
        let launch = Launch { rclone, log_file, config, config_pass: None };
        let (child, client) = spawn_healthy(&launch, bwlimit.as_deref(), &pidfile).await?;
        Ok(Self { child, client, pidfile, launch, bwlimit, stopped: false })
    }

    /// Whether `rcd` exited on its own, not stopped by rspace.
    pub(crate) fn crashed(&mut self) -> bool {
        !self.stopped && self.exited()
    }

    /// Whether `rcd` has definitely exited; an indeterminate `Err` is false.
    fn exited(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(Some(_)))
    }

    pub fn client(&self) -> &RcClient {
        &self.client
    }

    /// Stop the current daemon and spawn a fresh one on a new port, returning the
    /// new client. The new endpoint differs, so callers must adopt the returned
    /// client (the [`Service`] swaps it for all clones).
    ///
    /// [`Service`]: crate::Service
    pub async fn restart(&mut self) -> Result<RcClient, DaemonError> {
        let _ = self.client.quit().await;
        let _ = self.child.kill().await;
        let (child, client) = spawn_healthy(&self.launch, self.bwlimit.as_deref(), &self.pidfile).await?;
        self.child = child;
        self.client = client.clone();
        Ok(client)
    }

    /// Gracefully quit the daemon, falling back to a kill, then clear the pid
    /// file so the next launch has nothing to reap. Takes `&mut self` so it can
    /// run while the daemon is held behind a [`SharedDaemon`].
    pub async fn shutdown(&mut self) {
        self.stopped = true;
        // Skip `core/quit` only when it has definitely exited (it crashed); an
        // indeterminate `Err` still tries quit rather than risk a survivor.
        if !self.exited() {
            let _ = tokio::time::timeout(Duration::from_secs(2), self.client.quit()).await;
        }
        let _ = self.child.kill().await;
        let _ = std::fs::remove_file(&self.pidfile);
    }
}

/// Spawn `rclone rcd` on a fresh free port with random credentials, record its
/// pid, and wait until it answers `rc/noop`. Shared by `start` and `restart`.
async fn spawn_healthy(
    launch: &Launch,
    bwlimit: Option<&str>,
    pidfile: &Path,
) -> Result<(Child, RcClient), DaemonError> {
    let port = free_loopback_port().map_err(DaemonError::Port)?;
    let addr = format!("127.0.0.1:{port}");
    let user = token(16);
    let pass = token(32);

    let mut cmd = launch.command(["rcd"]);
    cmd.arg("--rc-addr")
        .arg(&addr)
        // Credentials go through the environment, never argv: a process command
        // line is world-readable (`ps -ax -o args=` — see proc.rs), and with
        // --rc-serve below these grant read/write on every configured remote.
        .env("RCLONE_RC_USER", &user)
        .env("RCLONE_RC_PASS", &pass)
        // Serve remote objects over the same HTTP endpoint for file previews.
        .arg("--rc-serve");
    // Job expiry is rclone's 60s default: every rc call (polls and listings
    // included) is registered as a job with its output, so a long expiry grows
    // rcd's memory without bound. Finished-task history lives in the UI.
    if let Some(rate) = bwlimit {
        cmd.arg("--bwlimit").arg(rate);
    }
    let child = cmd.spawn().map_err(DaemonError::Spawn)?;

    if let Some(pid) = child.id() {
        write_pidfile(pidfile, pid).map_err(DaemonError::PidFile)?;
    }

    let client = RcClient::new(format!("http://{addr}"), user, pass);
    await_healthy(&client, Duration::from_secs(10)).await?;
    Ok((child, client))
}

/// How `rcd` is launched.
#[derive(Clone)]
pub(crate) struct Launch {
    rclone: PathBuf,
    log_file: PathBuf,
    config: Option<PathBuf>,
    /// An encrypted config's password, once unlocked.
    pub(crate) config_pass: Option<String>,
}

impl Launch {
    /// `rclone <args>`, set up to run with no terminal; more args may follow.
    pub(crate) fn command<S: AsRef<std::ffi::OsStr>>(&self, args: impl IntoIterator<Item = S>) -> Command {
        let mut cmd = Command::new(&self.rclone);
        cmd.args(args);
        // Own process group: a terminal's Ctrl-C signals the whole foreground
        // group, which would kill rclone mid-teardown. rspace owns its lifecycle
        // (signal cleanup, `kill_on_drop`, pid-file reap).
        #[cfg(unix)]
        cmd.process_group(0);
        #[cfg(windows)]
        cmd.creation_flags(0x0000_0200 | crate::proc::NO_WINDOW); // CREATE_NEW_PROCESS_GROUP
        // On rclone alone: in rspace's own environment it would outlive a restart
        // that is meant to change it.
        if let Some(config) = &self.config {
            cmd.env("RCLONE_CONFIG", config);
        }
        // The password goes through the environment, never argv (world-readable).
        if let Some(pass) = &self.config_pass {
            cmd.env("RCLONE_CONFIG_PASS", pass);
        }
        // Never prompt for an encrypted config's password: rclone then fails
        // config reads with a clear error, answered by `config/unlock`.
        cmd.arg("--ask-password=false")
            // One log file beside the app's logs (rclone rotates it), at INFO so
            // per-file transfer errors and mount failures are recorded.
            .args(["--log-file".as_ref(), self.log_file.as_os_str()])
            .args(["--log-level", "INFO", "--log-file-max-size", "10M", "--log-file-max-backups=3"])
            // rclone resolves a `local` remote's relative paths (and bare `loc:`)
            // against its cwd; pin it to home so that doesn't depend on how rspace
            // was launched (Finder → `/`, terminal → the shell's cwd).
            .current_dir(std::env::home_dir().unwrap_or_else(|| "/".into()))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        cmd
    }
}

async fn await_healthy(client: &RcClient, timeout: Duration) -> Result<(), DaemonError> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if client.is_ready().await {
            return Ok(());
        }
        sleep(Duration::from_millis(100)).await;
    }
    Err(DaemonError::Unhealthy(timeout))
}

/// Resolves on the first termination signal. Unix: SIGINT/SIGTERM. Windows:
/// Ctrl-* events.
#[cfg(unix)]
pub(crate) async fn termination_signal() {
    use tokio::signal::unix::{SignalKind, signal};

    let (Ok(mut term), Ok(mut int)) = (signal(SignalKind::terminate()), signal(SignalKind::interrupt())) else {
        return std::future::pending().await;
    };
    tokio::select! {
        _ = term.recv() => {}
        _ = int.recv() => {}
    }
}

#[cfg(windows)]
pub(crate) async fn termination_signal() {
    use tokio::signal::windows;

    let (Ok(mut cc), Ok(mut brk), Ok(mut close), Ok(mut shutdown), Ok(mut logoff)) = (
        windows::ctrl_c(),
        windows::ctrl_break(),
        windows::ctrl_close(),
        windows::ctrl_shutdown(),
        windows::ctrl_logoff(),
    ) else {
        return std::future::pending().await;
    };
    tokio::select! {
        _ = cc.recv() => {}
        _ = brk.recv() => {}
        _ = close.recv() => {}
        _ = shutdown.recv() => {}
        _ = logoff.recv() => {}
    }
}

/// Upper bound on each teardown phase (unmounts, then daemon exit) before the
/// process gives up and exits anyway, on quit and on a signal. A stuck lock
/// (mid restart) is bounded too: the pid file and mount-table reap on the next
/// launch are the backstops for any survivor.
pub(crate) const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(4);

/// Kill daemons orphaned by crashed runs: every `rcd-<owner>.pid` beside
/// `pidfile` whose owning process is gone. A live instance's daemon is left
/// alone. Each pid is verified as an `rclone rcd` before signalling, so a
/// recycled pid is untouched.
pub fn reap_orphan(pidfile: &Path) {
    let (Some(dir), me) = (pidfile.parent(), std::process::id()) else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for path in entries.flatten().map(|e| e.path()) {
        let Some(owner) = pid_owner(&path) else {
            continue;
        };
        if owner == me || crate::proc::is_running(owner) {
            continue;
        }
        if let Some(pid) = read_pid(&path)
            && let Ok(pidfile) = path.metadata()
            && crate::proc::is_daemon(pid, &pidfile)
        {
            crate::proc::terminate(pid);
            // TERM runs rclone's exit-time unmount of what it still lists, a
            // `diskutil` that hangs (see `mount::release`) and outlives it.
            #[cfg(unix)]
            crate::proc::kill_group(pid);
        }
        let _ = std::fs::remove_file(&path);
    }
}

/// Owner process id encoded in an `rcd-<owner>.pid` file name.
fn pid_owner(path: &Path) -> Option<u32> {
    path.file_name()?.to_str()?.strip_prefix("rcd-")?.strip_suffix(".pid")?.parse().ok()
}

fn read_pid(pidfile: &Path) -> Option<u32> {
    std::fs::read_to_string(pidfile).ok()?.trim().parse().ok()
}

fn write_pidfile(path: &Path, pid: u32) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, pid.to_string())
}

/// Reserve a free loopback port via `:0`. rclone re-binds it moments later — a
/// benign race on a single-user loopback interface.
fn free_loopback_port() -> std::io::Result<u16> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    Ok(listener.local_addr()?.port())
}

/// A random hex token of exactly `len` chars for the daemon's rc auth.
fn token(len: usize) -> String {
    let mut bytes = vec![0u8; len.div_ceil(2)];
    getrandom::fill(&mut bytes).expect("system RNG unavailable");
    let mut s: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    s.truncate(len);
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_has_requested_length() {
        assert_eq!(token(24).len(), 24);
    }

    #[test]
    fn a_custom_config_reaches_rclone_only_when_set() {
        let config_env = |config: Option<&str>| {
            let config = config.map(PathBuf::from);
            let launch = Launch { rclone: "rclone".into(), log_file: "rclone.log".into(), config, config_pass: None };
            let cmd = launch.command(["rcd"]);
            cmd.as_std().get_envs().find(|(k, _)| *k == "RCLONE_CONFIG").map(|(_, v)| v.map(PathBuf::from))
        };
        assert_eq!(config_env(Some("custom.conf")), Some(Some("custom.conf".into())));
        assert_eq!(config_env(None), None, "the user's own RCLONE_CONFIG is left alone");
    }

    #[test]
    fn free_port_is_nonzero() {
        assert!(free_loopback_port().unwrap() > 0);
    }

    #[test]
    fn reap_orphan_is_noop_without_pidfile() {
        let dir = tempfile::tempdir().unwrap();
        reap_orphan(&dir.path().join("absent.pid"));
    }

    #[test]
    fn reap_orphan_clears_a_dead_owners_pidfile() {
        // Owner pid 1 is init, never an rspace instance, so this file is stale.
        // (The recorded pid is our own: alive, but not an `rclone rcd`, so it is
        // verified and left unsignalled — only the file goes.)
        let dir = tempfile::tempdir().unwrap();
        let ours = dir.path().join(format!("rcd-{}.pid", std::process::id()));
        let stale = dir.path().join("rcd-999999999.pid");
        write_pidfile(&stale, std::process::id()).unwrap();
        write_pidfile(&ours, std::process::id()).unwrap();
        reap_orphan(&ours);
        assert!(!stale.exists(), "a dead owner's pidfile is reaped");
        assert!(ours.exists(), "our own pidfile survives");
    }

    /// A process [`reap_orphan`] takes for a daemon; left alone, it exits
    /// successfully after 30 seconds.
    #[cfg(unix)]
    fn daemon_stand_in(_dir: &Path) -> std::process::Child {
        use std::os::unix::process::CommandExt;
        crate::proc::command("sh").args(["-c", "sleep 30; : rclone rcd"]).process_group(0).spawn().unwrap()
    }

    /// The same: `ping` under rclone's name.
    #[cfg(windows)]
    fn daemon_stand_in(dir: &Path) -> std::process::Child {
        let exe = dir.join("rclone.exe");
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        std::fs::copy(system.join("PING.EXE"), &exe).unwrap();
        crate::proc::command(exe).args(["-n", "31", "127.0.0.1"]).stdout(Stdio::null()).spawn().unwrap()
    }

    #[test]
    fn reap_orphan_kills_a_dead_owners_daemon() {
        let dir = tempfile::tempdir().unwrap();
        let mut daemon = daemon_stand_in(dir.path());
        write_pidfile(&dir.path().join("rcd-999999999.pid"), daemon.id()).unwrap();
        reap_orphan(&dir.path().join("rcd-1.pid"));
        assert!(!daemon.wait().unwrap().success(), "the orphaned daemon is killed");
    }

    #[cfg(windows)]
    #[test]
    fn reap_orphan_spares_a_process_that_reused_the_pid() {
        let dir = tempfile::tempdir().unwrap();
        let mut other = daemon_stand_in(dir.path());
        let stale = dir.path().join("rcd-999999999.pid");
        write_pidfile(&stale, other.id()).unwrap();
        let file = std::fs::File::options().write(true).open(&stale).unwrap();
        file.set_modified(std::time::SystemTime::now() - Duration::from_secs(60)).unwrap();
        reap_orphan(&dir.path().join("rcd-1.pid"));
        let running = other.try_wait().unwrap().is_none();
        other.kill().unwrap();
        other.wait().unwrap();
        assert!(running, "a process started after the pidfile was written is not the daemon");
        assert!(!stale.exists());
    }

    #[test]
    fn reap_orphan_spares_a_live_siblings_pidfile() {
        // The owner is alive (this test process stands in for a second
        // instance), so its daemon must not be touched.
        let dir = tempfile::tempdir().unwrap();
        let sibling = dir.path().join(format!("rcd-{}.pid", std::process::id()));
        write_pidfile(&sibling, std::process::id()).unwrap();
        reap_orphan(&dir.path().join("rcd-1.pid"));
        assert!(sibling.exists());
    }
}
