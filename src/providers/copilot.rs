//! GitHub Copilot monthly quotas from the (undocumented) endpoint the Copilot editors use.

use chrono::{DateTime, NaiveDate, Utc};
use serde::Deserialize;

use super::{env_nonempty, title_case, Ctx};
use crate::cmd::{self, RunError};
use crate::http;
use crate::model::{FetchError, Meter, MeterKind, NoteLevel, Usage};

const USER_URL: &str = "https://api.github.com/copilot_internal/user";
const NO_SEAT: &str = "HTTP 404 — this account has no Copilot seat, or GitHub changed the endpoint";
const REAUTH_HINT: &str = "run `gh auth login` or check GITHUB_TOKEN";

#[derive(Deserialize)]
struct UserResponse {
    copilot_plan: Option<String>,
    access_type_sku: Option<String>,
    quota_reset_date_utc: Option<DateTime<Utc>>,
    quota_reset_date: Option<String>,
    quota_snapshots: Option<std::collections::BTreeMap<String, Quota>>,
}

#[derive(Deserialize)]
struct Quota {
    #[serde(default)]
    unlimited: bool,
    has_quota: Option<bool>,
    entitlement: Option<f64>,
    remaining: Option<f64>,
    percent_remaining: Option<f64>,
    #[serde(default)]
    overage_count: f64,
}

pub fn fetch(ctx: &Ctx) -> Result<Usage, FetchError> {
    let data = match env_token() {
        Some((var, token)) => match request(ctx, &token, &format!("check {var}")) {
            // A repo-scoped CI token in the shell should not hide a working `gh` login.
            Err(FetchError::Failed(msg))
                if msg.starts_with(http::AUTH_REJECTED) || msg == NO_SEAT =>
            {
                match gh_token(ctx) {
                    Ok(gh) if gh != token => request(ctx, &gh, REAUTH_HINT)?,
                    Err(e @ FetchError::Failed(_)) => return Err(e),
                    _ => return Err(FetchError::Failed(msg)),
                }
            }
            other => other?,
        },
        None => request(ctx, &gh_token(ctx)?, REAUTH_HINT)?,
    };
    Ok(build_usage(data))
}

fn request(ctx: &Ctx, token: &str, auth_hint: &str) -> Result<UserResponse, FetchError> {
    let resp = http::send_mapped(
        ctx.client()?
            .get(USER_URL)
            .bearer_auth(token)
            .header("Accept", "application/vnd.github+json"),
        auth_hint,
        |code| (code == 404).then(|| NO_SEAT.to_string()),
    )?;
    http::read_json(resp)
}

/// `gh`'s login: `hosts.yml` names the active account, the Keychain holds its token.
pub(super) fn stores() -> Vec<super::Store> {
    let dir = env_nonempty("GH_CONFIG_DIR")
        .map(std::path::PathBuf::from)
        .or_else(|| env_nonempty("XDG_CONFIG_HOME").map(|d| std::path::PathBuf::from(d).join("gh")))
        .or_else(|| dirs::home_dir().map(|h| h.join(".config/gh")));
    let mut stores: Vec<super::Store> = dir
        .map(|d| super::Store::File(d.join("hosts.yml")))
        .into_iter()
        .collect();
    stores.push(super::Store::keychain("gh:github.com", None));
    stores
}

/// Same precedence as `gh` itself.
fn env_token() -> Option<(&'static str, String)> {
    ["GH_TOKEN", "GITHUB_TOKEN"]
        .into_iter()
        .find_map(|var| env_nonempty(var).map(|t| (var, t)))
}

fn gh_token(ctx: &Ctx) -> Result<String, FetchError> {
    let out = cmd::run(
        "gh",
        &["auth", "token", "--hostname", "github.com"],
        ctx.timeout,
    )
    .map_err(|e| match e {
        RunError::NotFound => FetchError::NotConfigured("`gh` is not installed".into()),
        RunError::TimedOut => FetchError::Failed("`gh auth token` timed out".into()),
        RunError::Other(e) => FetchError::Failed(format!("cannot run `gh`: {e}")),
    })?;

    let token = out.stdout.trim();
    if out.success() && !token.is_empty() {
        return Ok(token.to_string());
    }
    let err = out.last_error_line();
    if err.is_empty() || err.contains("no oauth token") || err.contains("not logged") {
        Err(FetchError::NotConfigured("`gh` is not logged in".into()))
    } else {
        Err(FetchError::Failed(format!("`gh auth token` failed: {err}")))
    }
}

fn build_usage(data: UserResponse) -> Usage {
    let mut usage = Usage {
        plan: plan_label(
            data.access_type_sku.as_deref(),
            data.copilot_plan.as_deref(),
        ),
        ..Usage::default()
    };

    let resets_at = data.quota_reset_date_utc.or_else(|| {
        data.quota_reset_date
            .as_deref()
            .and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
            .and_then(|d| d.and_hms_opt(0, 0, 0))
            .map(|dt| dt.and_utc())
    });
    // Quotas reset monthly: the window runs from the same day a month earlier.
    let window = resets_at.and_then(|end| {
        let start = end.checked_sub_months(chrono::Months::new(1))?;
        Some((end - start).num_seconds())
    });

    let mut quotas: Vec<_> = data
        .quota_snapshots
        .unwrap_or_default()
        .into_iter()
        .collect();
    quotas.sort_by_key(|(key, _)| quota_order(key));

    for (key, q) in quotas {
        let label = quota_label(&key);
        if q.unlimited {
            usage.meters.push(Meter {
                label,
                kind: MeterKind::Unlimited,
            });
            continue;
        }
        let entitlement = q.entitlement.unwrap_or(0.0);
        // Quotas the plan does not include are reported with a zero entitlement.
        if q.has_quota == Some(false) || entitlement <= 0.0 {
            continue;
        }
        // One source of truth for both the bar and "used / total"; overage shows as > 100 %.
        let used = match (q.remaining, q.percent_remaining) {
            (Some(remaining), _) => entitlement - remaining,
            (None, Some(pct_left)) => entitlement * (100.0 - pct_left) / 100.0,
            (None, None) => 0.0,
        }
        .max(0.0);
        let pct = used / entitlement * 100.0;
        let detail = format!("{} / {}", fmt_count(used), fmt_count(entitlement));
        usage
            .meters
            .push(Meter::percent(label.clone(), pct, Some(detail), resets_at).window(window));
        if q.overage_count > 0.0 {
            usage.note(
                NoteLevel::Warn,
                format!("{label}: {} over quota", fmt_count(q.overage_count)),
            );
        }
    }

    usage
}

fn plan_label(sku: Option<&str>, plan: Option<&str>) -> Option<String> {
    if let Some(sku) = sku {
        if sku.contains("educational") || sku.contains("student") {
            return Some("Pro (education)".into());
        }
        if sku.contains("pro_plus") || sku.contains("individual_pro") {
            return Some("Pro+".into());
        }
        if sku.starts_with("free_") {
            return Some("Free".into());
        }
    }
    Some(match plan? {
        "individual" => "Pro".to_string(),
        "individual_pro" => "Pro+".to_string(),
        other => title_case(other),
    })
}

fn quota_order(key: &str) -> (u8, String) {
    let rank = match key {
        "premium_interactions" => 0,
        "chat" => 1,
        "completions" => 2,
        _ => 3,
    };
    (rank, key.to_string())
}

fn quota_label(key: &str) -> String {
    match key {
        "premium_interactions" => "Premium requests".into(),
        "chat" => "Chat".into(),
        "completions" => "Completions".into(),
        other => title_case(&other.replace('_', " ")),
    }
}

fn fmt_count(n: f64) -> String {
    if n.fract().abs() < 1e-9 {
        format!("{n:.0}")
    } else {
        format!("{n:.1}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_plan_hides_missing_premium_quota() {
        let raw = r#"{
            "access_type_sku": "free_limited_copilot", "copilot_plan": "individual",
            "quota_snapshots": {
                "chat": {"unlimited": false, "has_quota": true, "entitlement": 200, "remaining": 150, "percent_remaining": 75.0, "overage_count": 0},
                "completions": {"unlimited": false, "has_quota": true, "entitlement": 2000, "remaining": 2000, "percent_remaining": 100.0, "overage_count": 0},
                "premium_interactions": {"unlimited": false, "has_quota": false, "entitlement": 0, "remaining": 0, "percent_remaining": 0.0, "overage_count": 0}
            },
            "quota_reset_date": "2026-11-01", "quota_reset_date_utc": "2026-11-01T00:00:00.000Z"
        }"#;
        let usage = build_usage(serde_json::from_str(raw).unwrap());
        assert_eq!(usage.plan.as_deref(), Some("Free"));
        let labels: Vec<_> = usage.meters.iter().map(|m| m.label.as_str()).collect();
        assert_eq!(labels, ["Chat", "Completions"]);
        match &usage.meters[0].kind {
            MeterKind::Percent {
                used_percent,
                detail,
                resets_at,
                window_secs,
            } => {
                assert_eq!(*used_percent, 25.0);
                assert_eq!(*window_secs, Some(31 * 86_400)); // Oct 1 – Nov 1
                assert_eq!(detail.as_deref(), Some("50 / 200"));
                assert_eq!(resets_at.unwrap().to_rfc3339(), "2026-11-01T00:00:00+00:00");
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn paid_plan_shows_premium_first_and_unlimited() {
        let raw = r#"{
            "copilot_plan": "individual",
            "quota_snapshots": {
                "chat": {"unlimited": true, "entitlement": 0, "remaining": 0},
                "premium_interactions": {"unlimited": false, "entitlement": 300, "remaining": -12, "percent_remaining": 0.0, "overage_count": 12}
            },
            "quota_reset_date": "2026-11-01"
        }"#;
        let usage = build_usage(serde_json::from_str(raw).unwrap());
        assert_eq!(usage.plan.as_deref(), Some("Pro"));
        let labels: Vec<_> = usage.meters.iter().map(|m| m.label.as_str()).collect();
        assert_eq!(labels, ["Premium requests", "Chat"]);
        match &usage.meters[0].kind {
            MeterKind::Percent {
                used_percent,
                detail,
                ..
            } => {
                assert_eq!(*used_percent, 104.0);
                assert_eq!(detail.as_deref(), Some("312 / 300"));
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(matches!(usage.meters[1].kind, MeterKind::Unlimited));
        assert_eq!(usage.notes.len(), 1);
    }

    #[test]
    fn plan_labels() {
        let cases = [
            (Some("free_limited_copilot"), Some("individual"), "Free"),
            (
                Some("free_educational_quota"),
                Some("individual"),
                "Pro (education)",
            ),
            (Some("copilot_pro_plus_monthly"), Some("individual"), "Pro+"),
            (Some("monthly_subscriber_quota"), Some("individual"), "Pro"),
            (None, Some("business"), "Business"),
        ];
        for (sku, plan, want) in cases {
            assert_eq!(plan_label(sku, plan).as_deref(), Some(want), "{sku:?}");
        }
    }
}
