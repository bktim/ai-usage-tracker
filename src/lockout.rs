//! "Everything is used up": when no enabled provider has a usable limit left, when does
//! the first one come back? Drives the menu-bar countdown and the terminal's banner.
//!
//! A provider is out when one of its account-wide limits is reached (Codex "5-hour" or
//! "Weekly"). A provider whose limits are all per model pool (Antigravity's "Gemini …" and
//! "Claude/GPT …") is out once any pool is: that is the red bar people see, and what they
//! wait for. A reached pool limit next to account-wide ones (Claude's "Weekly Opus")
//! doesn't count, since the other models still work.

use chrono::{DateTime, Utc};

use crate::model::{FetchError, MeterKind, Usage};
use crate::providers::ProviderId;
use crate::render::{exhausted, Report};
use crate::summary::split_label;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lockout {
    /// When the first provider becomes usable again; `None` if no reset time is known.
    pub until: Option<DateTime<Utc>>,
    /// The provider that comes back first.
    pub first: Option<ProviderId>,
    /// Some provider still has a usable model group (Antigravity's Claude/GPT while Gemini
    /// is used up), so not literally everything is used up.
    pub partial: bool,
}

impl Lockout {
    /// "All limits reached", or, when some model group is still usable, "Every provider
    /// hit a limit".
    pub fn headline(&self) -> &'static str {
        if self.partial {
            "Every provider hit a limit"
        } else {
            "All limits reached"
        }
    }
}

/// `Some` only when every provider that answered is out, and none failed to answer: a
/// provider we know nothing about might still be usable.
pub fn lockout<'a>(reports: impl IntoIterator<Item = &'a Report>) -> Option<Lockout> {
    let mut answered = 0;
    let mut partial = false;
    let mut best: Option<(DateTime<Utc>, ProviderId)> = None;
    for r in reports {
        let usage = match &r.outcome {
            Ok(u) => u,
            Err(FetchError::NotConfigured(_)) => continue,
            Err(FetchError::Failed(_)) => return None,
        };
        answered += 1;
        let (st, some_open) = state(usage);
        partial |= some_open;
        match st {
            State::Open => return None,
            State::Out(Some(t)) => {
                if best.is_none_or(|(b, _)| t < b) {
                    best = Some((t, r.id));
                }
            }
            State::Out(None) => {}
        }
    }
    (answered > 0).then(|| Lockout {
        until: best.map(|(t, _)| t),
        first: best.map(|(_, id)| id),
        partial,
    })
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum State {
    Open,
    /// Out until this time (unknown if `None`).
    Out(Option<DateTime<Utc>>),
}

/// The provider's state, and whether it has a model group still usable while it counts as out.
fn state(usage: &Usage) -> (State, bool) {
    // Account-wide limits, and per pool: (pool name, state).
    let mut global = State::Open;
    let mut has_global = false;
    let mut pools: Vec<(String, State)> = Vec::new();
    for m in &usage.meters {
        let (pool, out) = match &m.kind {
            MeterKind::Percent {
                used_percent,
                resets_at,
                ..
            } => (
                split_label(&m.label).0,
                exhausted(*used_percent).then_some(*resets_at),
            ),
            // A prepaid balance has no reset: out until topped up.
            MeterKind::Balance { amount, .. } => (String::new(), (*amount <= 0.0).then_some(None)),
            MeterKind::Unlimited => (split_label(&m.label).0, None),
        };
        let slot = if pool.is_empty() {
            has_global = true;
            &mut global
        } else {
            match pools.iter().position(|(p, _)| *p == pool) {
                Some(i) => &mut pools[i].1,
                None => {
                    pools.push((pool, State::Open));
                    &mut pools.last_mut().expect("just pushed").1
                }
            }
        };
        if let Some(reset) = out {
            *slot = both(*slot, State::Out(reset));
        }
    }
    // Usable if any pool is: the earliest pool to reopen decides.
    // Pool-only providers: out while any pool is, until the first of those reopens.
    let pooled = pools
        .iter()
        .map(|(_, s)| *s)
        .filter(|s| *s != State::Open)
        .reduce(|a, b| match (a, b) {
            (State::Out(Some(x)), State::Out(Some(y))) => State::Out(Some(x.min(y))),
            (State::Out(x), State::Out(y)) => State::Out(x.or(y)),
            (s, State::Open) | (State::Open, s) => s,
        })
        .unwrap_or(State::Open);
    if has_global {
        // Account-wide limits decide alone: once they reopen, a reached per-model limit
        // (Claude's "Weekly Opus") just means using another model.
        (global, false)
    } else {
        let some_open = pooled != State::Open && pools.iter().any(|(_, s)| *s == State::Open);
        (pooled, some_open)
    }
}

/// Out until both are open again.
fn both(a: State, b: State) -> State {
    match (a, b) {
        (State::Open, s) | (s, State::Open) => s,
        (State::Out(Some(x)), State::Out(Some(y))) => State::Out(Some(x.max(y))),
        _ => State::Out(None),
    }
}

/// "All limits reached — Codex is back in 1h 12m (15:30)" (or "Every provider hit a limit — …").
pub fn message(l: &Lockout, now: DateTime<Utc>) -> String {
    match (l.first, l.until) {
        (Some(id), Some(t)) => {
            let local = t.with_timezone(&chrono::Local);
            let when = if local.date_naive() == now.with_timezone(&chrono::Local).date_naive() {
                local.format("%H:%M").to_string()
            } else {
                local.format("%a %H:%M").to_string()
            };
            format!(
                "{} — {} is back in {} ({when})",
                l.headline(),
                id.short_name(),
                countdown(t, now)
            )
        }
        _ => l.headline().into(),
    }
}

/// "1h 12m", "12m", "2d 4h", "<1m": the countdown to `until`.
pub fn countdown(until: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let secs = (until - now).num_seconds();
    if secs < 60 {
        "<1m".into()
    } else {
        // Round up: "1m" until the very end, never "0m" early.
        crate::render::format_duration((secs as u64).div_ceil(60) * 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Meter;
    use chrono::Duration;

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
    fn counts_down_to_the_first_provider_back() {
        let now = Utc::now();
        let at = |m| Some(now + Duration::minutes(m));
        let reports = [
            // Codex: 5-hour used up, back in 3 h.
            ok(
                ProviderId::Codex,
                vec![
                    Meter::percent("5-hour", 100.0, None, at(180)),
                    Meter::percent("Weekly", 32.0, None, at(9000)),
                ],
            ),
            // Antigravity: both pools out; Claude/GPT reopens first, in 50 min.
            ok(
                ProviderId::Antigravity,
                vec![
                    Meter::percent("Gemini Weekly", 99.6, None, at(1440)),
                    Meter::percent("Claude/GPT 5-hour", 100.0, None, at(50)),
                ],
            ),
            Report {
                id: ProviderId::Grok,
                outcome: Err(FetchError::NotConfigured("no".into())),
            },
        ];
        let l = lockout(&reports).unwrap();
        assert_eq!(l.first, Some(ProviderId::Antigravity));
        assert_eq!(l.until, at(50));
        assert_eq!(countdown(l.until.unwrap(), now), "50m");
    }

    #[test]
    fn any_usable_pool_or_unknown_provider_means_not_locked_out() {
        let now = Utc::now();
        let soon = Some(now + Duration::minutes(30));
        // Opus-only limit reached: Sonnet still works.
        let claude = ok(
            ProviderId::Claude,
            vec![
                Meter::percent("5-hour", 40.0, None, soon),
                Meter::percent("Weekly Opus", 100.0, None, soon),
            ],
        );
        assert!(lockout(&[claude]).is_none());
        // Antigravity with every pool open.
        let agy = ok(
            ProviderId::Antigravity,
            vec![
                Meter::percent("Gemini Weekly", 40.0, None, soon),
                Meter::percent("Claude/GPT Weekly", 50.0, None, soon),
            ],
        );
        assert!(lockout(&[agy]).is_none());
        // One provider out, another failed to answer: can't say.
        let codex = ok(
            ProviderId::Codex,
            vec![Meter::percent("5-hour", 100.0, None, soon)],
        );
        let failed = Report {
            id: ProviderId::Claude,
            outcome: Err(FetchError::Failed("offline".into())),
        };
        assert!(lockout(&[codex, failed]).is_none());
        assert!(lockout(&[]).is_none());
    }

    #[test]
    fn account_wide_limit_outlasts_a_reopening_pool() {
        let now = Utc::now();
        let at = |m| Some(now + Duration::minutes(m));
        let claude = ok(
            ProviderId::Claude,
            vec![
                Meter::percent("Weekly", 100.0, None, at(600)),
                Meter::percent("Weekly Opus", 100.0, None, at(60)),
            ],
        );
        assert_eq!(lockout(&[claude]).unwrap().until, at(600));
    }

    #[test]
    fn a_model_limit_does_not_extend_the_account_wide_countdown() {
        let now = Utc::now();
        let at = |m| Some(now + Duration::minutes(m));
        let claude = ok(
            ProviderId::Claude,
            vec![
                Meter::percent("5-hour", 100.0, None, at(10)),
                Meter::percent("Weekly Opus", 100.0, None, at(5 * 24 * 60)),
            ],
        );
        assert_eq!(lockout(&[claude]).unwrap().until, at(10));
    }

    #[test]
    fn screenshot_case_claude_codex_and_one_antigravity_pool_out() {
        let now = Utc::now();
        let at = |m| Some(now + Duration::minutes(m));
        let reports = [
            ok(
                ProviderId::Claude,
                vec![
                    Meter::percent("5-hour", 100.0, None, at(26)),
                    Meter::percent("Weekly", 44.0, None, at(8000)),
                ],
            ),
            ok(
                ProviderId::Codex,
                vec![
                    Meter::percent("5-hour", 100.0, None, at(156)),
                    Meter::percent("Weekly", 32.0, None, at(8800)),
                ],
            ),
            ok(
                ProviderId::Antigravity,
                vec![
                    Meter::percent("Gemini 5-hour", 3.0, None, None),
                    Meter::percent("Gemini Weekly", 100.0, None, at(1397)),
                    Meter::percent("Claude/GPT 5-hour", 0.0, None, None),
                    Meter::percent("Claude/GPT Weekly", 50.0, None, at(2760)),
                ],
            ),
        ];
        let l = lockout(&reports).expect("every provider shows a reached limit");
        assert_eq!(l.first, Some(ProviderId::Claude));
        // Antigravity's Claude/GPT group still works: not "All limits reached".
        assert!(l.partial);
        assert!(message(&l, now).starts_with("Every provider hit a limit — Claude is back in 26m"));
        assert_eq!(countdown(l.until.unwrap(), now), "26m");
    }

    #[test]
    fn countdown_rounds_up_to_the_minute() {
        let now = Utc::now();
        assert_eq!(countdown(now + Duration::seconds(30), now), "<1m");
        assert_eq!(countdown(now + Duration::seconds(61), now), "2m");
        assert_eq!(countdown(now + Duration::minutes(72), now), "1h 12m");
    }
}
