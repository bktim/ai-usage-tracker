//! Apps started from Finder or launchd get neither your shell's `PATH` (needed for `gh`,
//! `agy`, `grok`, …) nor what it exports (`DEEPSEEK_API_KEY`, …). This loads both, once at
//! start-up, by asking your login shell to run `aiu --print-env`, as editors such as VS
//! Code do.
//!
//! The shell runs interactively, so exports in `~/.zshrc` or `~/.bashrc` count too. It
//! runs with a time limit, in its own process group (killed as a whole if it hangs), with
//! `AIU_RESOLVING_SHELL_ENV=1` set so a profile can skip slow or interactive parts. If
//! anything goes wrong, the app keeps the environment it was started with.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use crate::cmd::{self, RunError};

const TIMEOUT: Duration = Duration::from_secs(10);
pub const RESOLVING_VAR: &str = "AIU_RESOLVING_SHELL_ENV";

/// Variables describing the throwaway shell itself, not your environment.
const SKIP: [&str; 6] = ["_", "PWD", "OLDPWD", "SHLVL", "PS1", RESOLVING_VAR];

/// Loads the login shell's environment into this process; returns how many variables
/// were set. Must run before any other thread starts.
pub fn import() -> Result<usize, String> {
    let shell = login_shell().ok_or("no login shell found")?;
    let exe = std::env::current_exe().map_err(|e| format!("cannot locate aiu: {e}"))?;
    let exe = exe.to_str().ok_or("aiu's path is not valid UTF-8")?;
    let marker = format!("__AIU_ENV_{}__", std::process::id());
    let (flags, command) = invocation(&shell, exe, &marker);

    let mut args: Vec<&str> = flags.to_vec();
    args.push(&command);
    let out =
        cmd::run_with_env(&shell, &args, &[(RESOLVING_VAR, "1")], TIMEOUT).map_err(
            |e| match e {
                RunError::NotFound => format!("login shell {shell} not found"),
                RunError::TimedOut => format!(
                    "{shell} took over {}s to start — check your shell profile (it can test \
                 ${RESOLVING_VAR} to skip slow parts)",
                    TIMEOUT.as_secs()
                ),
                RunError::Other(e) => format!("cannot run {shell}: {e}"),
            },
        )?;
    let vars = parse(&out.stdout, &marker).ok_or_else(|| match out.last_error_line() {
        "" => format!("{shell} did not run aiu (exit {})", out.code.unwrap_or(-1)),
        line => format!("{shell} did not run aiu: {line}"),
    })?;
    let mut n = 0;
    for (key, value) in vars {
        if SKIP.contains(&key.as_str()) || key.is_empty() || key.contains('=') {
            continue;
        }
        if value.contains('\0') {
            continue;
        }
        if std::env::var(&key).ok().as_deref() != Some(value.as_str()) {
            // Single-threaded at this point: see the function docs.
            std::env::set_var(&key, &value);
            n += 1;
        }
    }
    Ok(n)
}

/// `$SHELL`, or the shell in the user database (launchd may not set `$SHELL`).
fn login_shell() -> Option<String> {
    if let Some(s) = std::env::var("SHELL").ok().filter(|s| !s.is_empty()) {
        return Some(s);
    }
    // SAFETY: getpwuid returns a pointer into static storage or null; we copy the string
    // out before any other call could overwrite it.
    unsafe {
        let pw = libc::getpwuid(libc::getuid());
        if pw.is_null() || (*pw).pw_shell.is_null() {
            return None;
        }
        let shell = std::ffi::CStr::from_ptr((*pw).pw_shell).to_str().ok()?;
        (!shell.is_empty()).then(|| shell.to_string())
    }
}

/// The flags and command string that make `shell` load the user's profile and run
/// `exe --print-env marker`. Each shell family quotes and spells "login" differently.
fn invocation(shell: &str, exe: &str, marker: &str) -> (&'static [&'static str], String) {
    let name = Path::new(shell)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(shell)
        .trim_start_matches('-');
    let posix_quote = |s: &str| format!("'{}'", s.replace('\'', r"'\''"));
    match name {
        // fish: no $0, and single quotes escape with a backslash.
        "fish" => (
            &["-l", "-i", "-c"],
            format!(
                "{} --print-env {marker}",
                format_args!("'{}'", exe.replace('\\', r"\\").replace('\'', r"\'"))
            ),
        ),
        // nu: `^` runs an external command; a single-quoted string has no escapes, so use
        // a raw string.
        "nu" => (
            &["-l", "-i", "-c"],
            format!("^r#'{exe}'# --print-env {marker}"),
        ),
        // csh/tcsh refuse -l together with other flags; their rc files load anyway.
        "csh" | "tcsh" => (
            &["-i", "-c"],
            format!("{} --print-env {marker}", posix_quote(exe)),
        ),
        "pwsh" | "powershell" => (
            &["-Login", "-Command"],
            format!("& '{}' --print-env {marker}", exe.replace('\'', "''")),
        ),
        // sh, bash, zsh, ksh, dash, …
        _ => (
            &["-i", "-l", "-c"],
            format!("{} --print-env {marker}", posix_quote(exe)),
        ),
    }
}

/// The output of `aiu --print-env <marker>`: the environment as JSON between two markers,
/// so whatever the profile prints around it is ignored.
pub fn print(marker: &str) {
    let env: BTreeMap<String, String> = std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .collect();
    let json = serde_json::to_string(&env).expect("strings serialize");
    print!("{marker}{json}{marker}");
}

fn parse(stdout: &str, marker: &str) -> Option<BTreeMap<String, String>> {
    let start = stdout.find(marker)? + marker.len();
    let len = stdout[start..].find(marker)?;
    serde_json::from_str(&stdout[start..start + len]).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = "/Applications/AI Usage.app/Contents/MacOS/aiu";

    #[test]
    fn quotes_for_each_shell_family() {
        let (flags, cmd) = invocation("/bin/zsh", EXE, "M");
        assert_eq!(flags, ["-i", "-l", "-c"]);
        assert_eq!(cmd, format!("'{EXE}' --print-env M"));

        let (flags, cmd) = invocation("/opt/homebrew/bin/fish", "/a/it's", "M");
        assert_eq!(flags, ["-l", "-i", "-c"]);
        assert_eq!(cmd, r"'/a/it\'s' --print-env M");

        assert_eq!(
            invocation("/bin/bash", "/a/it's", "M").1,
            r"'/a/it'\''s' --print-env M"
        );
        assert_eq!(invocation("/bin/tcsh", EXE, "M").0, ["-i", "-c"]);
        assert!(invocation("/usr/local/bin/nu", EXE, "M")
            .1
            .starts_with("^r#'"));
    }

    #[test]
    fn parses_env_between_markers() {
        let out = "motd noise\nM{\"PATH\":\"/bin\",\"KEY\":\"a\\nb\"}Mprompt";
        let env = parse(out, "M").unwrap();
        assert_eq!(env["PATH"], "/bin");
        assert_eq!(env["KEY"], "a\nb");
        assert!(parse("no markers", "M").is_none());
    }

    #[test]
    fn real_posix_shell_round_trip() {
        // `sh -i -l -c` the way the app runs it, against a stand-in for `aiu --print-env`.
        let script = std::env::temp_dir().join(format!("aiu-env-test-{}", std::process::id()));
        std::fs::write(
            &script,
            "#!/bin/sh\nprintf '@@{\"FROM_SHELL\":\"%s\"}@@' \"$AIU_RESOLVING_SHELL_ENV\"\n",
        )
        .unwrap();
        let _ = std::process::Command::new("chmod")
            .arg("+x")
            .arg(&script)
            .status();
        let (flags, command) = invocation("/bin/sh", script.to_str().unwrap(), "@@");
        let command = command.replace(" --print-env @@", "");
        let mut args = flags.to_vec();
        args.push(&command);
        let out = cmd::run_with_env("/bin/sh", &args, &[(RESOLVING_VAR, "1")], TIMEOUT)
            .ok()
            .unwrap();
        let _ = std::fs::remove_file(&script);
        let env = parse(&out.stdout, "@@");
        assert!(
            env.is_some(),
            "stdout {:?} stderr {:?}",
            out.stdout,
            out.stderr
        );
        assert_eq!(env.unwrap()["FROM_SHELL"], "1");
    }
}
