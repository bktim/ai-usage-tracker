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

const PROVIDERS: [&str; 13] = [
    "claude",
    "codex",
    "gemini",
    "cursor",
    "copilot",
    "antigravity",
    "grok",
    "opencode",
    "openrouter",
    "deepseek",
    "moonshot",
    "siliconflow",
    "minimax",
];

/// Where the providers that read a login file look for it, below the home directory.
const LOGIN_FILES: [(&str, &str); 6] = [
    ("claude", ".claude/.credentials.json"),
    ("codex", ".codex/auth.json"),
    ("gemini", ".gemini/oauth_creds.json"),
    ("grok", ".grok/auth.json"),
    ("opencode", ".local/share/opencode/auth.json"),
    ("cursor", ".config/Cursor/User/globalStorage/state.vscdb"),
];

/// Runs `aiu args` with nothing but an empty home and an empty PATH: no logins, no API keys
/// and no helper programs (`gh`, `agy`, `sqlite3`), so no provider is configured.
fn aiu(home: &Path, args: &[&str]) -> Output {
    aiu_env(home, args, &[])
}

/// Like [`aiu`], with `env` set too (it may override `HOME`).
fn aiu_env(home: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_aiu"))
        .args(args)
        .env_clear()
        .env("HOME", home)
        .env("PATH", home.join("bin"))
        .envs(env.iter().copied())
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
    let all = PROVIDERS.join(",");
    let args = ["--exclude", all.as_str()];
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

#[test]
fn each_provider_without_credentials_says_so_and_exits_1() {
    let home = Home::new();
    for id in PROVIDERS {
        let args = ["-p", id];
        let out = aiu(&home.0, &args);
        assert_exit(&out, 1, &args);
        let text = stdout(&out);
        assert!(text.contains("not configured: "), "{id}:\n{text}");
    }
    // PROVIDERS is complete.
    let out = aiu(&home.0, &["--json", "--all"]);
    let json: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(json["providers"].as_array().unwrap().len(), PROVIDERS.len());
}

/// Service accounts often have a home that doesn't exist, or isn't a directory at all.
#[test]
fn a_home_that_is_no_directory_counts_as_nothing_configured() {
    let home = Home::new();
    let missing = home.0.join("missing");
    for dir in ["/dev/null", missing.to_str().unwrap()] {
        // The cache too, so a run as root can't create the missing home.
        let env = [("HOME", dir), ("XDG_CACHE_HOME", "/dev/null")];
        for args in [&[][..], &["--all"]] {
            let out = aiu_env(&home.0, args, &env);
            assert_exit(&out, 1, args);
            let text = stdout(&out) + &stderr(&out);
            assert!(!text.contains("cannot "), "HOME={dir}:\n{text}");
        }
    }
}

/// A login that is there but can't be read is a failure (exit 2), not "not configured".
#[test]
#[cfg(unix)]
fn unreadable_logins_fail_with_a_message() {
    for (id, file) in LOGIN_FILES {
        let home = Home::new();
        let path = home.0.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        // A link to itself: unreadable even for root, unlike a file with mode 0.
        std::os::unix::fs::symlink(&path, &path).unwrap();
        let args = ["-p", id];
        let out = aiu(&home.0, &args);
        assert_exit(&out, 2, &args);
        let text = stdout(&out);
        assert!(text.contains("cannot read"), "{id}:\n{text}");
    }
}

#[test]
fn damaged_logins_fail_with_a_message() {
    for (id, file) in LOGIN_FILES {
        // Cursor's is a database, read by `sqlite3`.
        if id == "cursor" {
            continue;
        }
        let home = Home::new();
        write(&home.0.join(file), "{\"secret-value");
        let args = ["-p", id];
        let out = aiu(&home.0, &args);
        assert_exit(&out, 2, &args);
        let text = stdout(&out);
        assert!(text.contains("cannot "), "{id}:\n{text}");
        assert!(!text.contains("secret-value"), "{id}:\n{text}");
    }
}

fn write(path: &Path, contents: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

/// With a login for every provider that asks a server itself (all but Antigravity, whose
/// CLI does), and no way to reach one.
#[test]
#[cfg(unix)]
fn without_a_network_each_configured_provider_says_so_and_exits_2() {
    use std::os::unix::fs::PermissionsExt;
    let home = Home::new();
    let file = |path: &str, contents: &str| write(&home.0.join(path), contents);
    file(
        ".claude/.credentials.json",
        r#"{"claudeAiOauth":{"accessToken":"x"}}"#,
    );
    file(".codex/auth.json", r#"{"tokens":{"access_token":"x"}}"#);
    file(
        ".gemini/oauth_creds.json",
        r#"{"access_token":"x","expiry_date":99999999999999}"#,
    );
    file(".grok/auth.json", r#"{"a":{"key":"x"}}"#);
    file(".config/Cursor/User/globalStorage/state.vscdb", "");
    // Stands in for `sqlite3`: prints a token whose payload is {"sub":"a|b"}.
    file("bin/sqlite3", "#!/bin/sh\necho h.eyJzdWIiOiJhfGIifQ.s\n");
    let mode = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(home.0.join("bin/sqlite3"), mode).unwrap();
    let env = [
        // Nothing listens there, so no request leaves this machine.
        ("HTTPS_PROXY", "http://127.0.0.1:1"),
        ("GH_TOKEN", "x"),
        ("OPENCODE_GO_API_KEY", "x"),
        ("OPENROUTER_API_KEY", "x"),
        ("DEEPSEEK_API_KEY", "x"),
        ("MOONSHOT_API_KEY", "x"),
        ("SILICONFLOW_API_KEY", "x"),
        ("MINIMAX_ADMIN_API_KEY", "x"),
    ];
    let args = ["--exclude", "antigravity"];
    let out = aiu_env(&home.0, &args, &env);
    assert_exit(&out, 2, &args);
    let text = stdout(&out);
    assert_eq!(
        text.matches("could not connect (offline?)").count(),
        PROVIDERS.len() - 1,
        "{text}"
    );
}

/// Without usable root certificates no provider can be asked, but aiu still explains.
#[test]
fn damaged_root_certificates_are_explained() {
    let home = Home::new();
    let pem = home.0.join("ca.pem");
    write(
        &pem,
        "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n",
    );
    let ca = ("SSL_CERT_FILE", pem.to_str().unwrap());

    let args = ["--all"];
    assert_exit(&aiu_env(&home.0, &args, &[ca]), 1, &args);

    let args = ["-p", "deepseek"];
    let out = aiu_env(&home.0, &args, &[ca, ("DEEPSEEK_API_KEY", "x")]);
    assert_exit(&out, 2, &args);
    let text = stdout(&out);
    assert!(text.contains("CA certificates"), "{text}");
}

#[test]
fn an_absurd_expiry_date_does_not_panic() {
    let home = Home::new();
    write(
        &home.0.join(".grok/auth.json"),
        r#"{"a":{"key":"x","expires_at":"-262143-01-01T00:00:00Z"}}"#,
    );
    let args = ["-p", "grok"];
    let out = aiu(&home.0, &args);
    assert_exit(&out, 2, &args);
    let text = stdout(&out);
    assert!(text.contains("Grok login has expired"), "{text}");
}
