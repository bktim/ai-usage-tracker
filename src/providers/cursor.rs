//! Cursor plan usage, read with the login of the Cursor app on this machine: its access
//! token (in the app's `state.vscdb`, read-only via `sqlite3`) becomes the session cookie
//! cursor.com's own dashboard uses for `/api/usage-summary`.

use std::path::PathBuf;

use base64::Engine as _;
use chrono::{DateTime, Utc};
use serde::Deserialize;

use super::{env_nonempty, title_case, Ctx};
use crate::cmd::{self, RunError};
use crate::http;
use crate::model::{FetchError, Meter, NoteLevel, Usage};

const REAUTH_HINT: &str = "open Cursor and sign in again";
const SUMMARY_URL: &str = "https://cursor.com/api/usage-summary";

fn state_db() -> Option<PathBuf> {
    if let Some(p) = env_nonempty("CURSOR_STATE_DB") {
        return Some(p.into());
    }
    #[cfg(target_os = "macos")]
    let base = dirs::home_dir()?.join("Library/Application Support");
    #[cfg(not(target_os = "macos"))]
    let base = dirs::config_dir()?;
    Some(base.join("Cursor/User/globalStorage/state.vscdb"))
}

/// The signed-in account's email: the app's database changes all the time, its login
/// rarely.
pub(super) fn stores() -> Vec<super::Store> {
    let email = state_db().filter(|p| p.exists()).and_then(|db| {
        let query = "SELECT value FROM ItemTable WHERE key = 'cursorAuth/cachedEmail' LIMIT 1;";
        let out = cmd::run(
            "sqlite3",
            &["-readonly", db.to_str()?, query],
            std::time::Duration::from_secs(3),
        )
        .ok()?;
        out.success().then(|| out.stdout.trim().to_string())
    });
    vec![super::Store::Name(email)]
}

pub fn fetch(ctx: &Ctx) -> Result<Usage, FetchError> {
    let not_signed_in = || FetchError::NotConfigured("the Cursor app is not signed in here".into());
    let db = state_db().ok_or_else(not_signed_in)?;
    match std::fs::metadata(&db) {
        Ok(_) => {}
        Err(e) if crate::paths::is_missing(&e) => return Err(not_signed_in()),
        Err(e) => {
            return Err(FetchError::Failed(format!(
                "cannot read {}: {e}",
                db.display()
            )))
        }
    }
    let token = read_token(&db, ctx.timeout)?;
    let user = user_id(&token)?;
    let resp = http::send(
        ctx.client()?
            .get(SUMMARY_URL)
            .header(
                "Cookie",
                format!("WorkosCursorSessionToken={user}%3A%3A{token}"),
            )
            .header("Accept", "application/json"),
        REAUTH_HINT,
    )?;
    build_usage(http::read_json(resp)?)
}

fn read_token(db: &std::path::Path, timeout: std::time::Duration) -> Result<String, FetchError> {
    let db = db
        .to_str()
        .ok_or_else(|| FetchError::Failed("odd Cursor data path".into()))?;
    let query = "SELECT value FROM ItemTable WHERE key = 'cursorAuth/accessToken' LIMIT 1;";
    let out = match cmd::run("sqlite3", &["-readonly", db, query], timeout) {
        Ok(o) => o,
        Err(RunError::NotFound) => {
            return Err(FetchError::Failed(
                "`sqlite3` is needed to read Cursor's login".into(),
            ))
        }
        Err(RunError::TimedOut) => {
            return Err(FetchError::Failed(
                "reading Cursor's login timed out".into(),
            ))
        }
        Err(RunError::Other(e)) => {
            return Err(FetchError::Failed(format!("cannot run sqlite3: {e}")))
        }
    };
    if !out.success() {
        return Err(FetchError::Failed(format!(
            "cannot read Cursor's login: {}",
            out.last_error_line()
        )));
    }
    let token = out.stdout.trim().to_string();
    if token.is_empty() {
        return Err(FetchError::NotConfigured(
            "the Cursor app is not signed in".into(),
        ));
    }
    if token.starts_with("cursor-safe-storage:") {
        return Err(FetchError::Failed(
            "this Cursor version encrypts its login, which aiu can't read yet".into(),
        ));
    }
    Ok(token)
}

/// The user id cursor.com expects in the cookie: the last `|`-part of the JWT's `sub`.
fn user_id(jwt: &str) -> Result<String, FetchError> {
    let bad = || FetchError::Failed(format!("Cursor's login token looks wrong — {REAUTH_HINT}"));
    let payload = jwt.split('.').nth(1).ok_or_else(bad)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .map_err(|_| bad())?;
    let claims: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| bad())?;
    if let Some(exp) = claims["exp"].as_i64() {
        if exp <= Utc::now().timestamp() {
            return Err(FetchError::Failed(format!(
                "Cursor login has expired — {REAUTH_HINT}"
            )));
        }
    }
    let id = claims["sub"]
        .as_str()
        .and_then(|s| s.rsplit('|').next())
        .ok_or_else(bad)?;
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
    {
        return Err(bad());
    }
    Ok(id.to_string())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Summary {
    billing_cycle_start: Option<DateTime<Utc>>,
    billing_cycle_end: Option<DateTime<Utc>>,
    membership_type: Option<String>,
    #[serde(default)]
    is_unlimited: bool,
    individual_usage: Option<Individual>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Individual {
    plan: Option<Pool>,
    on_demand: Option<Pool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pool {
    #[serde(default)]
    enabled: bool,
    /// Cents.
    used: Option<f64>,
    limit: Option<f64>,
    /// Already in percent (36.0 means 36 %).
    total_percent_used: Option<f64>,
    auto_percent_used: Option<f64>,
    api_percent_used: Option<f64>,
}

fn plan_name(membership: &str) -> String {
    match membership {
        "free" => "Free".into(),
        "free_trial" => "Pro Trial".into(),
        "hobby" => "Hobby".into(),
        "pro" | "pro_student" => "Pro".into(),
        "pro_plus" => "Pro+".into(),
        "ultra" => "Ultra".into(),
        "team" => "Team".into(),
        "enterprise" => "Enterprise".into(),
        other => title_case(&other.replace('_', " ")),
    }
}

fn dollars(cents: f64) -> String {
    format!("${:.2}", cents / 100.0)
}

fn build_usage(s: Summary) -> Result<Usage, FetchError> {
    let mut usage = Usage {
        plan: s.membership_type.as_deref().map(plan_name),
        ..Usage::default()
    };
    let window = match (s.billing_cycle_start, s.billing_cycle_end) {
        (Some(a), Some(b)) if b > a => Some((b - a).num_seconds()),
        _ => None,
    };
    let reset = s.billing_cycle_end;
    let individual = s.individual_usage.unwrap_or(Individual {
        plan: None,
        on_demand: None,
    });
    if let Some(p) = individual.plan.filter(|p| p.enabled || p.used.is_some()) {
        let pct = p.total_percent_used.or(match (p.used, p.limit) {
            (Some(u), Some(l)) if l > 0.0 => Some(u / l * 100.0),
            _ => None,
        });
        if let Some(pct) = pct {
            let detail = match (p.used, p.limit) {
                (Some(u), Some(l)) if l > 0.0 => Some(format!("{} / {}", dollars(u), dollars(l))),
                _ => None,
            };
            usage.meters.push(
                Meter::percent("Monthly", pct.clamp(0.0, 100.0), detail, reset).window(window),
            );
        }
        for (label, v) in [
            ("Auto + Composer", p.auto_percent_used),
            ("API", p.api_percent_used),
        ] {
            if let Some(v) = v {
                usage
                    .meters
                    .push(Meter::percent(label, v.clamp(0.0, 100.0), None, reset).window(window));
            }
        }
    }
    if let Some(od) = individual.on_demand.filter(|o| o.enabled) {
        let used = od.used.unwrap_or(0.0);
        let text = match od.limit {
            Some(l) if l > 0.0 => format!("On-demand: {} of {} used", dollars(used), dollars(l)),
            _ => format!("On-demand: {} used", dollars(used)),
        };
        usage.note(NoteLevel::Info, text);
    }
    if usage.meters.is_empty() {
        if s.is_unlimited {
            usage.meters.push(Meter {
                label: "Plan".into(),
                kind: crate::model::MeterKind::Unlimited,
            });
        } else {
            return Err(FetchError::Failed(
                "Cursor reported no usage for this plan".into(),
            ));
        }
    }
    Ok(usage)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::MeterKind;

    #[test]
    fn maps_the_usage_summary() {
        let raw = r#"{
            "billingCycleStart":"2026-12-01T00:00:00.000Z","billingCycleEnd":"2026-12-31T00:00:00.000Z",
            "membershipType":"pro_plus","limitType":"user","isUnlimited":false,
            "individualUsage":{
                "plan":{"enabled":true,"used":1450,"limit":6000,"remaining":4550,"autoPercentUsed":12.5,"apiPercentUsed":30.0,"totalPercentUsed":24.2},
                "onDemand":{"enabled":true,"used":250,"limit":2000,"remaining":1750}
            }
        }"#;
        let u = build_usage(serde_json::from_str(raw).unwrap()).unwrap();
        assert_eq!(u.plan.as_deref(), Some("Pro+"));
        let got: Vec<_> = u
            .meters
            .iter()
            .map(|m| match &m.kind {
                MeterKind::Percent {
                    used_percent,
                    detail,
                    window_secs,
                    ..
                } => (
                    m.label.as_str(),
                    *used_percent,
                    detail.clone(),
                    *window_secs,
                ),
                _ => panic!(),
            })
            .collect();
        assert_eq!(
            got[0],
            (
                "Monthly",
                24.2,
                Some("$14.50 / $60.00".into()),
                Some(30 * 86_400)
            )
        );
        assert_eq!(got[1].0, "Auto + Composer");
        assert_eq!(got[2].0, "API");
        assert_eq!(u.notes[0].text, "On-demand: $2.50 of $20.00 used");
    }

    #[test]
    fn user_id_comes_from_the_jwt_subject() {
        let enc = |v: serde_json::Value| {
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v.to_string())
        };
        let future = Utc::now().timestamp() + 3600;
        let jwt = format!(
            "h.{}.s",
            enc(serde_json::json!({"sub": "auth0|user_01ABC", "exp": future}))
        );
        assert_eq!(user_id(&jwt).unwrap(), "user_01ABC");
        let expired = format!("h.{}.s", enc(serde_json::json!({"sub": "x|u1", "exp": 1})));
        assert!(user_id(&expired).is_err());
        let odd = format!(
            "h.{}.s",
            enc(serde_json::json!({"sub": "x|u;1", "exp": future}))
        );
        assert!(user_id(&odd).is_err());
    }
}
