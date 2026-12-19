//! The last result from every provider, shared by every way aiu runs (terminal, `--line`,
//! menu-bar app) in `~/Library/Caches/aiu/usage.json` (or the platform's cache dir).
//!
//! It makes `aiu` answer instantly: the table is drawn from here at once, then updated in
//! place as live answers arrive. It also means a provider that is briefly unreachable
//! still shows its last known numbers, marked as such, instead of a bare error.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use chrono::{DateTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};

use crate::model::{FetchError, NoteLevel, Usage};
use crate::providers::ProviderId;
use crate::render::{format_duration, Report};

/// How long a provider's last good numbers stand in for a failed refresh in the terminal
/// and `--json`. Status bars use the shorter [`crate::summary::STALE_MAX`].
pub const LAST_GOOD_FOR: chrono::TimeDelta = chrono::TimeDelta::hours(2);

#[derive(Serialize, Deserialize, Default)]
struct File {
    providers: BTreeMap<ProviderId, Entry>,
}

#[derive(Serialize, Deserialize, Clone)]
struct Entry {
    /// Which account the entry is for: a hash of what chooses it (see
    /// [`ProviderId::account_env`]), never the values themselves. An entry for another
    /// account is treated as missing.
    #[serde(default)]
    account: String,
    /// When this provider was last asked, Unix seconds.
    checked: i64,
    outcome: Outcome,
    /// The last successful answer and when it came, kept across failures.
    last_good: Option<(i64, Usage)>,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(tag = "status", content = "data", rename_all = "snake_case")]
enum Outcome {
    Ok,
    Failed(String),
    NotConfigured(String),
}

/// Numbers that stand in for a failed refresh, and when they were fetched.
pub type LastGood = BTreeMap<ProviderId, (DateTime<Utc>, Usage)>;

fn path() -> Option<PathBuf> {
    Some(crate::paths::cache_dir()?.join("usage.json"))
}

fn read(path: &Path) -> File {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// This process's entry for `id`, if it is for the account this process would use.
fn entry<'a>(file: &'a File, id: ProviderId, account: &str) -> Option<&'a Entry> {
    file.providers.get(&id).filter(|e| e.account == account)
}

/// Records live results. Failures to write are ignored: the cache is optional.
pub fn save(reports: &[Report], now: DateTime<Utc>) {
    if let Some(path) = path() {
        save_at(&path, reports, now, &|id| id.account_key());
    }
}

fn save_at(
    path: &Path,
    reports: &[Report],
    now: DateTime<Utc>,
    account: &dyn Fn(ProviderId) -> String,
) {
    let dir = path.parent().expect("has parent");
    let _ = crate::paths::create_private_dir(dir);
    // Held from reading to replacing, so two processes saving at once (the menu-bar app
    // and a terminal) don't each write back the file without the other's results.
    let Ok(lock) = crate::paths::create_private(&path.with_extension("lock")) else {
        return;
    };
    if lock.lock().is_err() {
        return;
    }
    let mut file = read(path);
    for r in reports {
        let account = account(r.id);
        let previous = file
            .providers
            .remove(&r.id)
            .filter(|p| p.account == account);
        let (outcome, last_good) = match &r.outcome {
            Ok(u) => (Outcome::Ok, Some((now.timestamp(), u.clone()))),
            Err(FetchError::Failed(m)) => (
                Outcome::Failed(m.clone()),
                previous.and_then(|p| p.last_good),
            ),
            Err(FetchError::NotConfigured(m)) => (Outcome::NotConfigured(m.clone()), None),
        };
        file.providers.insert(
            r.id,
            Entry {
                account,
                checked: now.timestamp(),
                outcome,
                last_good,
            },
        );
    }
    let Ok(body) = serde_json::to_vec(&file) else {
        return;
    };
    let _ = crate::paths::write_private_atomic(path, &body);
}

/// What was last seen for each of `selected`, in that order, exactly as it was (a failure
/// stays a failure: see [`fill_in_failures`]), and when the oldest of them was checked.
/// `None` unless every one of them has an entry for the account in use.
pub fn load(selected: &[ProviderId], now: DateTime<Utc>) -> Option<(Vec<Report>, DateTime<Utc>)> {
    load_from(&read(&path()?), selected, now, &|id| id.account_key())
}

fn load_from(
    file: &File,
    selected: &[ProviderId],
    now: DateTime<Utc>,
    account: &dyn Fn(ProviderId) -> String,
) -> Option<(Vec<Report>, DateTime<Utc>)> {
    let mut oldest = now;
    let mut reports = Vec::new();
    for &id in selected {
        let e = entry(file, id, &account(id))?;
        let checked = Utc.timestamp_opt(e.checked, 0).single()?;
        oldest = oldest.min(checked);
        let outcome = match &e.outcome {
            Outcome::Ok => Ok(e.last_good.clone()?.1),
            Outcome::Failed(m) => Err(FetchError::Failed(m.clone())),
            Outcome::NotConfigured(m) => Err(FetchError::NotConfigured(m.clone())),
        };
        reports.push(Report { id, outcome });
    }
    Some((reports, oldest))
}

/// The last good numbers of each failed report fetched within `max_age`.
pub fn last_good(reports: &[Report], now: DateTime<Utc>, max_age: chrono::TimeDelta) -> LastGood {
    match path() {
        Some(p) => last_good_from(&read(&p), reports, now, max_age, &|id| id.account_key()),
        None => LastGood::new(),
    }
}

fn last_good_from(
    file: &File,
    reports: &[Report],
    now: DateTime<Utc>,
    max_age: chrono::TimeDelta,
    account: &dyn Fn(ProviderId) -> String,
) -> LastGood {
    reports
        .iter()
        .filter(|r| matches!(r.outcome, Err(FetchError::Failed(_))))
        .filter_map(|r| {
            let (at, usage) = entry(file, r.id, &account(r.id))?.last_good.clone()?;
            let at = Utc.timestamp_opt(at, 0).single()?;
            (now - at <= max_age).then_some((r.id, (at, usage)))
        })
        .collect()
}

/// For display only: replaces failures that have recent enough last good numbers with
/// those numbers, plus a note saying so. Decide success or failure before calling this.
pub fn fill_in_failures(
    reports: Vec<Report>,
    now: DateTime<Utc>,
    max_age: chrono::TimeDelta,
) -> Vec<Report> {
    let good = last_good(&reports, now, max_age);
    with_last_good(reports, now, &good)
}

fn with_last_good(reports: Vec<Report>, now: DateTime<Utc>, good: &LastGood) -> Vec<Report> {
    reports
        .into_iter()
        .map(|r| {
            let (Err(FetchError::Failed(msg)), Some((at, usage))) = (&r.outcome, good.get(&r.id))
            else {
                return r;
            };
            let mut usage = usage.clone();
            let age = format_duration((now - *at).num_seconds().max(60) as u64);
            usage.note(
                NoteLevel::Warn,
                format!("couldn't refresh ({msg}) — showing numbers from {age} ago"),
            );
            Report {
                id: r.id,
                outcome: Ok(usage),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Meter;

    fn usage(p: f64) -> Usage {
        Usage {
            meters: vec![Meter::percent("5-hour", p, None, None)],
            ..Default::default()
        }
    }

    #[test]
    fn usage_round_trips_through_json() {
        let mut u = usage(42.0);
        u.meters[0] = Meter::percent("5-hour", 42.0, Some("1 / 2".into()), Some(Utc::now()))
            .window(Some(18_000));
        u.note(NoteLevel::Warn, "hi");
        let back: Usage = serde_json::from_str(&serde_json::to_string(&u).unwrap()).unwrap();
        assert_eq!(format!("{back:?}"), format!("{u:?}"));
    }

    fn failed(id: ProviderId) -> Report {
        Report {
            id,
            outcome: Err(FetchError::Failed("offline".into())),
        }
    }

    fn ok(id: ProviderId, p: f64) -> Report {
        Report {
            id,
            outcome: Ok(usage(p)),
        }
    }

    fn temp_cache(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("aiu-snap-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("usage.json")
    }

    #[test]
    fn failures_fall_back_to_recent_good_numbers() {
        let now = Utc::now();
        let mut file = File::default();
        let entry = |good_mins_ago: i64| Entry {
            account: "a".into(),
            checked: now.timestamp(),
            outcome: Outcome::Failed("offline".into()),
            last_good: Some((
                (now - chrono::Duration::minutes(good_mins_ago)).timestamp(),
                usage(7.0),
            )),
        };
        file.providers.insert(ProviderId::Claude, entry(12));
        file.providers.insert(ProviderId::Codex, entry(60 * 5));
        let reports = vec![failed(ProviderId::Claude), failed(ProviderId::Codex)];
        let good = last_good_from(&file, &reports, now, LAST_GOOD_FOR, &|_| "a".into());
        let out = with_last_good(reports, now, &good);
        let claude = out[0].outcome.as_ref().unwrap();
        assert!(
            claude.notes[0].text.contains("from 12m ago"),
            "{:?}",
            claude.notes
        );
        assert!(out[1].outcome.is_err(), "too old to stand in");
        // A shorter policy (status bars) turns down the same numbers.
        let reports = vec![failed(ProviderId::Claude)];
        let strict = chrono::TimeDelta::minutes(10);
        assert!(last_good_from(&file, &reports, now, strict, &|_| "a".into()).is_empty());
    }

    #[test]
    fn a_failure_stays_a_failure_when_loaded() {
        let path = temp_cache("failure");
        let now = Utc::now();
        let acct = |_| "a".to_string();
        save_at(&path, &[ok(ProviderId::Claude, 5.0)], now, &acct);
        save_at(&path, &[failed(ProviderId::Claude)], now, &acct);
        let (reports, _) = load_from(&read(&path), &[ProviderId::Claude], now, &acct).unwrap();
        assert!(matches!(reports[0].outcome, Err(FetchError::Failed(_))));
        // The last good numbers survive the failure, apart from it.
        let good = last_good_from(&read(&path), &reports, now, LAST_GOOD_FOR, &acct);
        assert!(good.contains_key(&ProviderId::Claude));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn another_accounts_numbers_are_never_used() {
        let path = temp_cache("account");
        let now = Utc::now();
        save_at(&path, &[ok(ProviderId::Codex, 5.0)], now, &|_| "A".into());
        let file = read(&path);
        let b = |_| "B".to_string();
        assert!(load_from(&file, &[ProviderId::Codex], now, &b).is_none());
        let reports = [failed(ProviderId::Codex)];
        assert!(last_good_from(&file, &reports, now, LAST_GOOD_FOR, &b).is_empty());
        // B fails: A's last good numbers are not carried over as B's.
        save_at(&path, &reports, now, &b);
        assert!(last_good_from(&read(&path), &reports, now, LAST_GOOD_FOR, &b).is_empty());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn concurrent_saves_keep_every_providers_result() {
        let path = temp_cache("concurrent");
        let now = Utc::now();
        std::thread::scope(|s| {
            for id in ProviderId::ALL {
                let path = &path;
                s.spawn(move || {
                    for _ in 0..20 {
                        save_at(path, &[ok(id, 1.0)], now, &|_| "a".into());
                    }
                });
            }
        });
        let file = read(&path);
        assert_eq!(file.providers.len(), ProviderId::ALL.len());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
