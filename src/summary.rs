//! `aiu --line`: a one-line summary for status bars (herdr, tmux, …), served from a cache
//! so it returns instantly. The menu-bar app refreshes the cache whenever it fetches.

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::model::{FetchError, MeterKind};
use crate::providers::ProviderId;
use crate::render::{percent, severity, Report, Severity};

/// How old a cached line may be before it is refreshed in the background.
pub const MAX_AGE: Duration = Duration::from_secs(5 * 60);

/// Status bars show a provider's last good numbers in place of a failure only this long,
/// so a blip of network trouble doesn't flash "✗" but an outage soon shows as one.
pub const STALE_MAX: chrono::TimeDelta = chrono::TimeDelta::minutes(15);

/// Window words providers put in meter labels, and their short forms.
const WINDOWS: [(&str, &str); 4] = [
    ("5-hour", "5h"),
    ("Daily", "day"),
    ("Weekly", "week"),
    ("Monthly", "month"),
];

/// Splits "Gemini Weekly" into ("Gemini", "week"), "Weekly Opus" into ("Opus", "week").
pub fn split_label(label: &str) -> (String, &'static str) {
    for (word, short) in WINDOWS {
        if let Some(pos) = label.find(word) {
            let pool = format!("{} {}", &label[..pos], &label[pos + word.len()..]);
            return (pool.split_whitespace().collect::<Vec<_>>().join(" "), short);
        }
    }
    (label.to_string(), "")
}

/// "Claude 12/32%  Codex 9/17%  Antigravity 20/99%!"
///
/// Per provider: the highest percent in each time window (5-hour first, then the longer
/// ones), slash-separated. `!` marks a provider with a limit at 90 % or more, or an
/// exhausted balance, since status bars like herdr's strip colours.
pub fn line(reports: &[Report]) -> String {
    let mut parts = Vec::new();
    for r in reports {
        let name = r.id.short_name();
        let usage = match &r.outcome {
            Ok(u) => u,
            Err(FetchError::Failed(_)) => {
                parts.push(format!("{name} ✗"));
                continue;
            }
            Err(FetchError::NotConfigured(_)) => continue,
        };
        // Highest percent per window, in WINDOWS order, then windowless limits.
        let mut per_window: Vec<(usize, f64)> = Vec::new();
        let mut balance: Option<(String, bool)> = None;
        for m in &usage.meters {
            match &m.kind {
                MeterKind::Percent { used_percent, .. } => {
                    let (_, short) = split_label(&m.label);
                    let rank = WINDOWS
                        .iter()
                        .position(|(_, s)| *s == short)
                        .unwrap_or(WINDOWS.len());
                    match per_window.iter_mut().find(|(r, _)| *r == rank) {
                        Some((_, v)) => *v = v.max(*used_percent),
                        None => per_window.push((rank, *used_percent)),
                    }
                }
                MeterKind::Balance {
                    amount, currency, ..
                } if balance.is_none() => {
                    balance = Some((format!("{currency} {amount:.2}"), *amount <= 0.0));
                }
                _ => {}
            }
        }
        per_window.sort_by_key(|(rank, _)| *rank);
        if per_window.is_empty() {
            if let Some((b, empty)) = balance {
                parts.push(format!("{name} {b}{}", if empty { "!" } else { "" }));
            }
            continue;
        }
        let nums: Vec<String> = per_window
            .iter()
            .map(|(_, v)| percent(*v).trim_end_matches('%').to_string())
            .collect();
        let hot = per_window
            .iter()
            .any(|(_, v)| severity(*v) == Severity::Critical);
        parts.push(format!(
            "{name} {}%{}",
            nums.join("/"),
            if hot { "!" } else { "" }
        ));
    }
    // Everything used up: how long until something works again.
    if let Some(until) = crate::lockout::lockout(reports).and_then(|l| l.until) {
        parts.push(format!(
            "⏳ {}",
            crate::lockout::countdown(until, chrono::Utc::now())
        ));
    }
    parts.join("  ")
}

fn cache_dir() -> Option<PathBuf> {
    crate::paths::cache_dir()
}

fn selection_key(selected: &[ProviderId]) -> String {
    selected
        .iter()
        .map(|p| p.short_name().to_lowercase())
        .collect::<Vec<_>>()
        .join(",")
}

/// What a cached line is for: the selection and the logins in use (see
/// [`ProviderId::account_key`]), so a line is never shown for another account.
fn line_key(selected: &[ProviderId]) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    for id in selected {
        hash.update(id.account_key().as_bytes());
    }
    let hex: String = hash.finalize()[..4]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("{} {hex}", selection_key(selected))
}

/// One cache file (and refresh marker) per selection and accounts, so the menu-bar app
/// and a shell with a different selection (`-p`, `AIU_DISABLE`) or account don't keep
/// overwriting each other's line.
fn cache_path(key: &str) -> Option<PathBuf> {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(key.as_bytes());
    let hex: String = digest.iter().take(4).map(|b| format!("{b:02x}")).collect();
    Some(cache_dir()?.join(format!("line-{hex}.txt")))
}

/// Line files and markers left unused this long (for accounts no longer in use) are removed.
const UNUSED_FOR: Duration = Duration::from_secs(24 * 3600);

/// Stores `line` as the summary for `selected`. Failures are ignored: the cache is optional.
pub fn store(selected: &[ProviderId], line: &str) {
    let key = line_key(selected);
    let Some(path) = cache_path(&key) else {
        return;
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let _ = crate::paths::create_private_dir(path.parent().expect("has parent"));
    let body = format!("{now}\t{key}\n{line}\n");
    let _ = crate::paths::write_private_atomic(&path, body.as_bytes());
    if let Some(dir) = path.parent() {
        // The single shared cache file of aiu 0.3.
        let _ = std::fs::remove_file(dir.join("line.txt"));
        let _ = std::fs::remove_file(dir.join("line.refreshing"));
        remove_unused(dir);
    }
}

fn remove_unused(dir: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let name = e.file_name();
        let name = name.to_string_lossy();
        let unused = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > UNUSED_FOR);
        if unused && name.starts_with("line-") {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// The cached line for exactly this key (see [`line_key`]), and its age.
fn load_key(key: &str) -> Option<(String, Duration)> {
    parse(&std::fs::read_to_string(cache_path(key)?).ok()?, key)
}

fn parse(raw: &str, want: &str) -> Option<(String, Duration)> {
    let (header, line) = raw.split_once('\n')?;
    let (ts, key) = header.split_once('\t')?;
    if key != want {
        return None;
    }
    let written = UNIX_EPOCH + Duration::from_secs(ts.parse().ok()?);
    let age = SystemTime::now()
        .duration_since(written)
        .unwrap_or(Duration::ZERO);
    Some((line.trim_end().to_string(), age))
}

/// With no cached line yet, waits this long for a background refresh before printing a
/// placeholder: status bars kill slow commands (herdr after 5 s), and a fetch killed
/// half-way would never fill the cache.
pub const COLD_WAIT: Duration = Duration::from_secs(3);

/// Printed while the first refresh is still running.
pub const PLACEHOLDER: &str = "aiu …";

/// The line from this cache, refreshed in the background (`aiu <args> --refresh-line`)
/// when it is old. With nothing cached yet for this selection and these accounts, the
/// refresh runs in a separate process, which a status bar's timeout cannot kill half-way,
/// and its line is shown if it comes within [`COLD_WAIT`].
pub fn cached_line(selected: &[ProviderId], args: &[String]) -> String {
    let key = line_key(selected);
    if let Some((line, age)) = load_key(&key) {
        if age > MAX_AGE {
            refresh_in_background(&key, args);
        }
        return line;
    }
    refresh_in_background(&key, args);
    let deadline = std::time::Instant::now() + COLD_WAIT;
    loop {
        if let Some((line, _)) = load_key(&key) {
            return line;
        }
        if std::time::Instant::now() >= deadline {
            return PLACEHOLDER.into();
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Takes the right to refresh by touching `marker`, unless it was touched within the last
/// minute. Creates the cache directory first: on a fresh install it doesn't exist yet.
fn claim_refresh(marker: &std::path::Path) -> bool {
    let recent = std::fs::metadata(marker)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < Duration::from_secs(60));
    if recent {
        return false;
    }
    if let Some(dir) = marker.parent() {
        let _ = crate::paths::create_private_dir(dir);
    }
    crate::paths::create_private(marker).is_ok()
}

/// Starts `aiu <args> --refresh-line` detached, unless a refresh started within the last minute.
fn refresh_in_background(key: &str, args: &[String]) {
    let Some(path) = cache_path(key) else {
        return;
    };
    if !claim_refresh(&path.with_extension("refreshing")) {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let mut cmd = std::process::Command::new(exe);
    cmd.args(args)
        .arg("--refresh-line")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        // Own process group: survives the status bar killing ours on timeout.
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let _ = cmd.spawn();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Meter, Usage};

    #[test]
    fn labels_split_into_pool_and_window() {
        assert_eq!(split_label("5-hour"), (String::new(), "5h"));
        assert_eq!(split_label("Gemini Weekly"), ("Gemini".into(), "week"));
        assert_eq!(split_label("Weekly Opus"), ("Opus".into(), "week"));
        assert_eq!(
            split_label("Claude/GPT 5-hour"),
            ("Claude/GPT".into(), "5h")
        );
        assert_eq!(split_label("Extra usage"), ("Extra usage".into(), ""));
    }

    fn ok(id: ProviderId, meters: Vec<Meter>) -> Report {
        Report {
            id,
            outcome: Ok(Usage {
                meters,
                ..Default::default()
            }),
        }
    }

    #[test]
    fn line_shows_worst_per_window_and_flags_hot_providers() {
        let p = |l: &str, v: f64| Meter::percent(l, v, None, None);
        let reports = [
            ok(
                ProviderId::Claude,
                vec![p("5-hour", 12.0), p("Weekly", 32.4)],
            ),
            ok(
                ProviderId::Antigravity,
                vec![
                    p("Gemini 5-hour", 20.0),
                    p("Gemini Weekly", 99.5),
                    p("Claude/GPT 5-hour", 0.0),
                    p("Claude/GPT Weekly", 50.0),
                ],
            ),
            Report {
                id: ProviderId::Grok,
                outcome: Err(FetchError::Failed("boom".into())),
            },
            Report {
                id: ProviderId::Copilot,
                outcome: Err(FetchError::NotConfigured("no".into())),
            },
        ];
        assert_eq!(
            line(&reports),
            "Claude 12/32%  Antigravity 20/100%!  Grok ✗"
        );
    }

    #[test]
    fn line_flags_an_exhausted_balance() {
        let balance = |amount| Meter {
            label: "Balance".into(),
            kind: MeterKind::Balance {
                amount,
                currency: "USD".into(),
                detail: None,
            },
        };
        let reports = [
            ok(ProviderId::Deepseek, vec![balance(-0.01)]),
            ok(ProviderId::Grok, vec![balance(4.2)]),
        ];
        assert_eq!(line(&reports), "DeepSeek USD -0.01!  Grok USD 4.20");
    }

    #[test]
    fn first_refresh_works_without_a_cache_dir() {
        let dir = std::env::temp_dir().join(format!("aiu-cold-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let marker = dir.join("aiu").join("line-0.refreshing");
        assert!(claim_refresh(&marker), "fresh install: no cache dir yet");
        assert!(
            !claim_refresh(&marker),
            "a second refresh within the minute"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn each_selection_has_its_own_cache_file() {
        // Keys as `line_key` builds them, without asking the Keychain for real logins.
        let a = cache_path(&format!(
            "{} 00000000",
            selection_key(&[ProviderId::Deepseek])
        ));
        let b = cache_path(&format!(
            "{} 00000000",
            selection_key(&[ProviderId::Deepseek, ProviderId::Openrouter])
        ));
        assert!(a.is_some() && a != b);
    }

    #[test]
    fn cache_only_matches_the_same_key() {
        let raw = "0\tclaude,codex 0011aabb\nClaude 1/2%\n";
        let (line, age) = parse(raw, "claude,codex 0011aabb").unwrap();
        assert_eq!(line, "Claude 1/2%");
        assert!(age > MAX_AGE);
        assert!(parse(raw, "claude 0011aabb").is_none());
        assert!(
            parse(raw, "claude,codex 99999999").is_none(),
            "another account"
        );
    }

    #[test]
    fn another_login_in_the_same_store_gets_its_own_line() {
        // Grok's login is a plain file, so this needs no real account or Keychain.
        let dir = std::env::temp_dir().join(format!("aiu-grok-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let _env = crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        std::env::set_var("GROK_HOME", &dir);
        let auth = dir.join("auth.json");
        std::fs::write(&auth, r#"{"account":"A"}"#).unwrap();
        let (key_a, line_a) = (
            ProviderId::Grok.account_key(),
            line_key(&[ProviderId::Grok]),
        );
        std::thread::sleep(Duration::from_millis(20));
        // Same directory, same size, another account.
        std::fs::write(&auth, r#"{"account":"B"}"#).unwrap();
        assert_ne!(ProviderId::Grok.account_key(), key_a);
        assert_ne!(line_key(&[ProviderId::Grok]), line_a);
        assert_ne!(
            cache_path(&line_key(&[ProviderId::Grok])),
            cache_path(&line_a)
        );
        std::env::remove_var("GROK_HOME");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
