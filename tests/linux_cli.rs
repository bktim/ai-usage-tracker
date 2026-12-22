//! The CLI end to end on a machine with no provider set up, as a fresh Linux install is:
//! every command runs, none panics, and each exits with its documented status.
//!
//! Not on macOS: there aiu reads the real login Keychain, which a temporary home can't hide.
#![cfg(not(target_os = "macos"))]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

/// A home directory of its own, removed when dropped.
struct Home(PathBuf);

impl Home {
    fn new() -> Home {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "aiu-cli-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        Home(dir)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs `aiu args` with nothing but an empty home and an empty PATH: no logins, no API keys
/// and no helper programs (`gh`, `agy`, `sqlite3`), so no provider is configured.
fn aiu(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_aiu"))
        .args(args)
        .env_clear()
        .env("HOME", home)
        .env("PATH", home.join("bin"))
        .output()
        .expect("aiu runs")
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
fn every_provider_excluded_exits_1() {
    let home = Home::new();
    let all = "claude,codex,grok,copilot,antigravity,opencode,deepseek,moonshot,siliconflow,gemini,cursor,openrouter";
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
