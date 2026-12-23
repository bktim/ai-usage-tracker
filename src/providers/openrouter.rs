//! OpenRouter: the spending limit on your API key and what you've spent, from the
//! documented `GET /api/v1/key` (https://openrouter.ai/docs/api-reference/api-keys/get-current-key).

use chrono::{DateTime, Datelike, Duration, NaiveTime, TimeZone, Utc};
use serde::Deserialize;

use super::{api_key, Ctx};
use crate::http;
use crate::model::{FetchError, Meter, MeterKind, NoteLevel, Usage, DAY, WEEK};

pub const KEY_ENV: &str = "OPENROUTER_API_KEY";
/// Keychain item for a key pasted into the menu-bar app.
pub const KEYCHAIN_SERVICE: &str = "aiu: OpenRouter API key";
const URL: &str = "https://openrouter.ai/api/v1/key";
const REAUTH_HINT: &str = "check OPENROUTER_API_KEY (or the key saved in aiu)";

pub fn fetch(ctx: &Ctx) -> Result<Usage, FetchError> {
    let key = api_key(KEY_ENV, KEYCHAIN_SERVICE, ctx.timeout)?;
    #[derive(Deserialize)]
    struct Wrapper {
        data: KeyInfo,
    }
    let w: Wrapper = http::send_json(ctx.client()?.get(URL).bearer_auth(key), REAUTH_HINT)?;
    Ok(build_usage(w.data, Utc::now()))
}

#[derive(Deserialize)]
struct KeyInfo {
    /// USD.
    limit: Option<f64>,
    limit_remaining: Option<f64>,
    /// "daily", "weekly", "monthly", or null for a lifetime limit.
    limit_reset: Option<String>,
    #[serde(default)]
    usage: f64,
    #[serde(default)]
    usage_daily: f64,
    #[serde(default)]
    usage_monthly: f64,
    #[serde(default)]
    is_free_tier: bool,
    free_model_daily_requests: Option<FreeRequests>,
}

#[derive(Deserialize)]
struct FreeRequests {
    used: Option<f64>,
    limit: Option<f64>,
}

/// The next reset of an OpenRouter UTC window: midnight, Monday 00:00, or the 1st.
fn next_reset(kind: &str, now: DateTime<Utc>) -> Option<(DateTime<Utc>, i64)> {
    let midnight = |d: chrono::NaiveDate| Utc.from_utc_datetime(&d.and_time(NaiveTime::MIN));
    let today = now.date_naive();
    match kind {
        "daily" => Some((midnight(today + Duration::days(1)), DAY)),
        "weekly" => {
            let to_monday = 7 - today.weekday().num_days_from_monday() as i64;
            Some((midnight(today + Duration::days(to_monday)), WEEK))
        }
        "monthly" => {
            let (y, m) = if today.month() == 12 {
                (today.year() + 1, 1)
            } else {
                (today.year(), today.month() + 1)
            };
            let first = chrono::NaiveDate::from_ymd_opt(y, m, 1)?;
            let start = chrono::NaiveDate::from_ymd_opt(today.year(), today.month(), 1)?;
            Some((midnight(first), (first - start).num_seconds()))
        }
        _ => None,
    }
}

fn build_usage(k: KeyInfo, now: DateTime<Utc>) -> Usage {
    let mut usage = Usage {
        plan: k.is_free_tier.then(|| "Free".to_string()),
        ..Usage::default()
    };
    let reset = k.limit_reset.as_deref().and_then(|r| next_reset(r, now));
    let label = match k.limit_reset.as_deref() {
        Some("daily") => "Daily limit",
        Some("weekly") => "Weekly limit",
        Some("monthly") => "Monthly limit",
        _ => "Key limit",
    };
    match k.limit {
        // null means no limit (per the API docs); zero means nothing may be spent.
        None => usage.meters.push(Meter {
            label: "Key limit".into(),
            kind: MeterKind::Unlimited,
        }),
        Some(limit) if limit <= 0.0 => usage.meters.push(
            Meter::percent(label, 100.0, Some("$0.00 limit".into()), reset.map(|r| r.0))
                .window(reset.map(|r| r.1)),
        ),
        Some(limit) => {
            let used = k
                .limit_remaining
                .map(|r| limit - r)
                .unwrap_or(k.usage)
                .max(0.0);
            usage.meters.push(
                Meter::percent(
                    label,
                    (used / limit * 100.0).clamp(0.0, 100.0),
                    Some(format!("${used:.2} / ${limit:.2}")),
                    reset.map(|r| r.0),
                )
                .window(reset.map(|r| r.1)),
            );
        }
    }
    if let Some(FreeRequests {
        used: Some(used),
        limit: Some(limit),
    }) = k.free_model_daily_requests.filter(|_| k.is_free_tier)
    {
        if limit > 0.0 {
            let reset = next_reset("daily", now);
            usage.meters.push(
                Meter::percent(
                    "Free models",
                    (used / limit * 100.0).clamp(0.0, 100.0),
                    Some(format!("{used:.0} / {limit:.0} requests")),
                    reset.map(|r| r.0),
                )
                .window(reset.map(|r| r.1)),
            );
        }
    }
    usage.note(
        NoteLevel::Info,
        format!(
            "Spent ${:.2} today, ${:.2} this month",
            k.usage_daily, k.usage_monthly
        ),
    );
    usage
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(raw: &str) -> KeyInfo {
        serde_json::from_str(raw).unwrap()
    }

    #[test]
    fn monthly_limit_from_the_documented_example() {
        // From the API reference's example response.
        let k = info(
            r#"{"label":"sk-or-v1-au7...890","limit":100,"limit_remaining":74.5,"limit_reset":"monthly","usage":25.5,"usage_daily":25.5,"usage_weekly":25.5,"usage_monthly":25.5,"is_free_tier":false}"#,
        );
        let now = Utc.with_ymd_and_hms(2026, 12, 13, 10, 0, 0).unwrap();
        let u = build_usage(k, now);
        let MeterKind::Percent {
            used_percent,
            detail,
            resets_at,
            window_secs,
        } = &u.meters[0].kind
        else {
            panic!()
        };
        assert_eq!(u.meters[0].label, "Monthly limit");
        assert!((used_percent - 25.5).abs() < 1e-9);
        assert_eq!(detail.as_deref(), Some("$25.50 / $100.00"));
        assert_eq!(
            *resets_at,
            Some(Utc.with_ymd_and_hms(2027, 1, 1, 0, 0, 0).unwrap())
        );
        assert_eq!(*window_secs, Some(31 * DAY));
        assert_eq!(u.notes[0].text, "Spent $25.50 today, $25.50 this month");
    }

    #[test]
    fn a_zero_limit_is_used_up_not_unlimited() {
        let u = build_usage(
            info(r#"{"limit":0,"limit_remaining":0,"usage":0}"#),
            Utc::now(),
        );
        let MeterKind::Percent {
            used_percent,
            detail,
            ..
        } = &u.meters[0].kind
        else {
            panic!("{:?}", u.meters[0].kind)
        };
        assert_eq!(*used_percent, 100.0);
        assert_eq!(detail.as_deref(), Some("$0.00 limit"));
    }

    #[test]
    fn no_limit_and_weekly_reset() {
        let u = build_usage(info(r#"{"limit":null,"usage":3}"#), Utc::now());
        assert!(matches!(u.meters[0].kind, MeterKind::Unlimited));
        // Sunday 2026-12-13 → Monday 2026-12-14 00:00 UTC.
        let sun = Utc.with_ymd_and_hms(2026, 12, 13, 22, 0, 0).unwrap();
        assert_eq!(
            next_reset("weekly", sun).unwrap().0,
            Utc.with_ymd_and_hms(2026, 12, 14, 0, 0, 0).unwrap()
        );
    }
}
