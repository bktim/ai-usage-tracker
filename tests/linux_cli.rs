//! The CLI end to end on a machine with no provider set up, as a fresh Linux install is:
//! every command runs, none panics, and each exits with its documented status.
//!
//! Not on macOS: there aiu reads the real login Keychain, which a temporary home can't hide.
#![cfg(not(target_os = "macos"))]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

/// A private home directory this run created, removed when dropped.
struct Home(PathBuf);

impl Home {
    fn new() -> Home {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        Home::create_in(&std::env::temp_dir(), || {
            NEXT.fetch_add(1, Ordering::Relaxed)
        })
    }

    /// Creates a fresh directory in `parent`, never adopting one that already exists:
    /// on a name collision it tries the next name, so `Drop` only deletes what this run made.
    fn create_in(parent: &Path, mut next: impl FnMut() -> u32) -> Home {
        for _ in 0..1000 {
            let dir = parent.join(format!("aiu-cli-test-{}-{}", std::process::id(), next()));
            match private_dir().create(&dir) {
                Ok(()) => {
                    let home = Home(dir);
                    private_dir().create(home.0.join("bin")).unwrap();
                    return home;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("can't create {}: {e}", dir.display()),
            }
        }
        panic!("no free test home name in {}", parent.display());
    }
}

/// Creates exactly one directory (no parents, fails if it exists), readable only by us.
fn private_dir() -> std::fs::DirBuilder {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn test_home_never_adopts_or_deletes_an_existing_directory() {
    let parent = Home::new();
    let taken = parent
        .0
        .join(format!("aiu-cli-test-{}-0", std::process::id()));
    std::fs::create_dir(&taken).unwrap();
    std::fs::write(taken.join("keep"), "keep").unwrap();

    let mut n = 0;
    let home = Home::create_in(&parent.0, || {
        n += 1;
        n - 1
    });
    assert_ne!(home.0, taken);
    assert!(home.0.join("bin").is_dir());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&home.0).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }
    let created = home.0.clone();
    drop(home);

    assert!(!created.exists());
    assert_eq!(std::fs::read_to_string(taken.join("keep")).unwrap(), "keep");
}

/// Runs `aiu args` with nothing but an empty home and an empty PATH: no logins, no API keys
/// and no helper programs (`gh`, `agy`, `sqlite3`), so no provider is configured.
fn aiu(home: &Path, args: &[&str]) -> Output {
    command(home, args).output().expect("aiu runs")
}

fn command(home: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_aiu"));
    command
        .args(args)
        .env_clear()
        .env("HOME", home)
        .env("PATH", home.join("bin"));
    command
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// Exits with `code` and without a panic.
fn assert_exit(out: &Output, code: i32, args: &[&str]) {
    let err = stderr(out);
    assert!(!err.contains("panicked"), "aiu {args:?} panicked:\n{err}");
    assert_eq!(
        out.status.code(),
        Some(code),
        "aiu {args:?}\nstdout:\n{}\nstderr:\n{err}",
        stdout(out)
    );
}

#[test]
fn nothing_configured_exits_1_and_says_what_to_set_up() {
    let home = Home::new();
    let args = [];
    let out = aiu(&home.0, &args);
    assert_exit(&out, 1, &args);
    let err = stderr(&out);
    assert!(err.contains("No AI providers are configured"), "{err}");
    assert!(err.contains("aiu --all"), "{err}");
}

#[test]
fn all_lists_every_provider_with_a_setup_hint() {
    let home = Home::new();
    let args = ["--all"];
    let out = aiu(&home.0, &args);
    assert_exit(&out, 1, &args);
    let text = stdout(&out);
    for name in ["Claude", "Codex", "Gemini", "Copilot", "DeepSeek"] {
        assert!(text.contains(name), "{name} missing:\n{text}");
    }
    assert!(text.contains("not configured"), "{text}");
    // Pasting a key into the menu-bar app's Keychain isn't possible here: say so.
    assert!(text.contains("no Keychain here"), "{text}");
}

#[test]
fn timeout_and_provider_filter_exit_1() {
    let home = Home::new();
    for args in [
        &["--timeout", "3"][..],
        &["--provider", "claude"],
        &["-p", "claude,deepseek", "--timeout", "1"],
        &["--exclude", "claude"],
        &["--color", "never", "--all"],
    ] {
        assert_exit(&aiu(&home.0, args), 1, args);
    }
}

#[test]
fn json_with_nothing_configured_is_valid_and_exits_1() {
    let home = Home::new();
    let args = ["--json", "--all"];
    let out = aiu(&home.0, &args);
    assert_exit(&out, 1, &args);
    let text = stdout(&out);
    serde_json::from_str::<serde_json::Value>(&text).unwrap_or_else(|e| panic!("{e}:\n{text}"));
}

#[test]
fn mistral_shows_a_setup_hint_and_an_unreachable_host_exits_2() {
    let home = Home::new();
    let args = ["--all", "--provider", "mistral"];
    let out = aiu(&home.0, &args);
    assert_exit(&out, 1, &args);
    assert!(stdout(&out).contains("MISTRAL_API_KEY"), "{}", stdout(&out));

    // A proxy nobody listens on: the request fails without leaving this machine.
    let args = ["--provider", "mistral"];
    let out = command(&home.0, &args)
        .env("MISTRAL_API_KEY", "test-key")
        .env("HTTPS_PROXY", "http://127.0.0.1:1")
        .output()
        .expect("aiu runs");
    assert_exit(&out, 2, &args);
    assert!(
        stdout(&out).contains("could not connect"),
        "{}",
        stdout(&out)
    );
}

#[test]
fn every_provider_excluded_exits_1() {
    let home = Home::new();
    let all = "claude,codex,grok,copilot,antigravity,opencode,deepseek,moonshot,siliconflow,mistral,gemini,cursor,openrouter";
    let args = ["--exclude", all];
    let out = aiu(&home.0, &args);
    assert_exit(&out, 1, &args);
    assert!(stderr(&out).contains("nothing to show"), "{}", stderr(&out));
}

#[test]
fn line_always_exits_0() {
    let home = Home::new();
    let args = ["--line"];
    assert_exit(&aiu(&home.0, &args), 0, &args);
}

#[test]
fn version_and_help_exit_0() {
    let home = Home::new();
    for args in [&["--version"][..], &["--help"]] {
        assert_exit(&aiu(&home.0, args), 0, args);
    }
}

#[test]
fn bad_timeout_is_a_usage_error() {
    let home = Home::new();
    let args = ["--timeout", "0"];
    assert_exit(&aiu(&home.0, &args), 2, &args);
}

#[test]
fn tray_explains_it_needs_macos() {
    let home = Home::new();
    let args = ["--tray"];
    let out = aiu(&home.0, &args);
    assert_exit(&out, 2, &args);
    let err = stderr(&out);
    assert!(err.contains("only available on macOS"), "{err}");
    assert!(
        err.contains("aiu --watch") && err.contains("aiu --line"),
        "{err}"
    );
    // An honest message, not clap's "unexpected argument".
    assert!(!err.contains("unexpected argument"), "{err}");
    // A hidden flag: --help doesn't offer what this system can't do.
    let help = stdout(&aiu(&home.0, &["--help"]));
    assert!(!help.contains("--tray"), "{help}");
}

#[test]
fn uninstall_with_nothing_to_remove_succeeds() {
    let home = Home::new();
    let args = ["--uninstall"];
    let out = aiu(&home.0, &args);
    assert_exit(&out, 0, &args);
    assert!(
        stdout(&out).contains("nothing to remove"),
        "{}",
        stdout(&out)
    );
}
