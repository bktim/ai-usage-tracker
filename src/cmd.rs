//! Running credential helpers (`security`, `gh`, `sqlite3`, …) safely.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// Secrets providers read from the environment; helpers never need them.
pub const SECRET_ENV: [&str; 10] = [
    "DEEPSEEK_API_KEY",
    "MINIMAX_ADMIN_API_KEY",
    "MOONSHOT_API_KEY",
    "OPENROUTER_API_KEY",
    "SILICONFLOW_API_KEY",
    "OPENCODE_GO_API_KEY",
    "OPENCODE_GO_AUTH_COOKIE",
    "GEMINI_OAUTH_CLIENT_SECRET",
    "GITHUB_TOKEN",
    "GH_TOKEN",
];

pub struct Output {
    /// `None` if the process was killed by a signal.
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }

    /// The last non-empty stderr line, which is usually the actual error.
    pub fn last_error_line(&self) -> &str {
        self.stderr
            .lines()
            .rev()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("")
    }
}

pub enum RunError {
    /// The program does not exist (not installed, or not on PATH).
    NotFound,
    TimedOut,
    /// The program exists but could not be started (permissions, bad binary, …).
    Other(String),
}

/// Most output kept per stream; helpers print a token or a small JSON document.
const MAX_OUTPUT: u64 = 4 * 1024 * 1024;

/// Runs `program args…` with stdin closed, secrets stripped from the environment,
/// and a hard deadline covering both the process and its output: anything still holding
/// the output pipes open at the deadline (a background child, say) is killed with it.
pub fn run(program: &str, args: &[&str], timeout: Duration) -> Result<Output, RunError> {
    run_with_env(program, args, &[], timeout)
}

/// Like [`run`], additionally setting `extra_env` on the child process.
pub fn run_with_env(
    program: &str,
    args: &[&str],
    extra_env: &[(&str, &str)],
    timeout: Duration,
) -> Result<Output, RunError> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for var in SECRET_ENV {
        cmd.env_remove(var);
    }
    for &(key, val) in extra_env {
        cmd.env(key, val);
    }
    // Its own process group, so a timeout can kill anything the helper started too.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn().map_err(|e| {
        if crate::paths::is_missing(&e) {
            RunError::NotFound
        } else {
            RunError::Other(e.to_string())
        }
    })?;

    // Drain both pipes concurrently so a chatty helper cannot block on a full pipe.
    let stdout = drain(child.stdout.take());
    let stderr = drain(child.stderr.take());

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
            _ => {
                kill_group(&mut child);
                let _ = child.wait();
                return Err(RunError::TimedOut);
            }
        }
    };

    // The helper has exited, but something it started may still hold the pipes open.
    let left = || deadline.saturating_duration_since(Instant::now());
    match (stdout.recv_timeout(left()), stderr.recv_timeout(left())) {
        (Ok(stdout), Ok(stderr)) => Ok(Output {
            code: status.code(),
            stdout,
            stderr,
        }),
        _ => {
            // The group outlives its leader while any member lives, so its id is still
            // ours to signal.
            kill_group(&mut child);
            Err(RunError::TimedOut)
        }
    }
}

fn kill_group(child: &mut std::process::Child) {
    #[cfg(unix)]
    if let Ok(pid) = libc::pid_t::try_from(child.id()) {
        // SAFETY: plain syscall; the group id is the child's pid (process_group(0)).
        unsafe { libc::killpg(pid, libc::SIGKILL) };
    }
    let _ = child.kill();
}

/// Reads a pipe to the end, keeping the first [`MAX_OUTPUT`] bytes. The rest is still read
/// (and dropped) so the helper never blocks on a full pipe; invalid UTF-8 is replaced.
fn drain<R: Read + Send + 'static>(pipe: Option<R>) -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut p) = pipe {
            let _ = (&mut p).take(MAX_OUTPUT).read_to_end(&mut buf);
            let _ = std::io::copy(&mut p, &mut std::io::sink());
        }
        let _ = tx.send(String::from_utf8_lossy(&buf).into_owned());
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_output_and_strips_secrets() {
        let _env = crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let before: Vec<_> = SECRET_ENV.map(|v| (v, std::env::var_os(v))).into();
        for var in SECRET_ENV {
            std::env::set_var(var, "should-not-leak");
        }
        let script = format!(
            "echo out; echo err >&2; echo \"keys={}\"; exit 3",
            SECRET_ENV.map(|v| format!("${v}")).join("")
        );
        let out = run("/bin/sh", &["-c", &script], Duration::from_secs(5));
        for (var, value) in before {
            match value {
                Some(v) => std::env::set_var(var, v),
                None => std::env::remove_var(var),
            }
        }
        let out = out.ok().unwrap();
        assert_eq!(out.code, Some(3));
        assert_eq!(out.stdout, "out\nkeys=\n");
        assert_eq!(out.last_error_line(), "err");
    }

    #[test]
    fn every_provider_secret_is_stripped() {
        for var in [
            crate::providers::deepseek::KEY_ENV,
            crate::providers::minimax::KEY_ENV,
            crate::providers::moonshot::KEY_ENV,
            crate::providers::openrouter::KEY_ENV,
            crate::providers::siliconflow::KEY_ENV,
            "OPENCODE_GO_API_KEY",
            "OPENCODE_GO_AUTH_COOKIE",
            "GH_TOKEN",
            "GITHUB_TOKEN",
        ] {
            assert!(SECRET_ENV.contains(&var), "{var} reaches helpers");
        }
    }

    #[test]
    fn deadline_covers_background_children_holding_the_pipes() {
        let start = Instant::now();
        assert!(matches!(
            run(
                "/bin/sh",
                &["-c", "sleep 2 & exit 0"],
                Duration::from_millis(200)
            ),
            Err(RunError::TimedOut)
        ));
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn kills_on_timeout_and_reports_missing_program() {
        assert!(matches!(
            run("/bin/sleep", &["5"], Duration::from_millis(100)),
            Err(RunError::TimedOut)
        ));
        assert!(matches!(
            run("/nonexistent/helper", &[], Duration::from_secs(1)),
            Err(RunError::NotFound)
        ));
        // Exists but is not executable: a real error, not "not installed".
        assert!(matches!(
            run("/etc/hosts", &[], Duration::from_secs(1)),
            Err(RunError::Other(_))
        ));
    }

    #[test]
    fn timeout_kills_grandchildren_too() {
        let marker = std::env::temp_dir().join(format!("aiu-cmd-test-{}", std::process::id()));
        let script = format!("(sleep 1; touch '{}') & wait", marker.display());
        assert!(matches!(
            run("/bin/sh", &["-c", &script], Duration::from_millis(200)),
            Err(RunError::TimedOut)
        ));
        thread::sleep(Duration::from_millis(1500));
        let survived = marker.exists();
        let _ = std::fs::remove_file(&marker);
        assert!(!survived, "the background child outlived the timeout");
    }

    #[test]
    fn keeps_non_utf8_output() {
        let out = run("/usr/bin/printf", &["ok\\377"], Duration::from_secs(5))
            .ok()
            .unwrap();
        assert_eq!(out.stdout, "ok\u{FFFD}");
    }
}
