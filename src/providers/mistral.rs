//! Mistral: the API and Vibe budgets of the current billing period, from the documented
//! (beta) `GET /v1/billing/budget` (docs.mistral.ai/api/endpoint/beta/billing).

use chrono::{DateTime, Months, Utc};
use serde::Deserialize;

use super::{api_key, Ctx};
use crate::http;
use crate::model::{FetchError, Meter, NoteLevel, Usage, HOUR, WEEK};

pub const KEY_ENV: &str = "MISTRAL_API_KEY";
/// Keychain item for a key pasted into the menu-bar app.
pub const KEYCHAIN_SERVICE: &str = "aiu: Mistral API key";
const URL: &str = "https://api.mistral.ai/v1/billing/budget";
const REAUTH_HINT: &str = "check MISTRAL_API_KEY (or the key saved in aiu)";

pub fn fetch(ctx: &Ctx) -> Result<Usage, FetchError> {
    let key = api_key(KEY_ENV, KEYCHAIN_SERVICE, ctx.timeout)?;
    let resp = http::send_mapped(
        ctx.client.get(URL).bearer_auth(key),
        REAUTH_HINT,
        status_message,
    )?;
    Ok(build_usage(http::read_json(resp)?))
}

/// The docs give 403 a meaning of its own: the key is fine, but its owner has no budget.
fn status_message(code: u16) -> Option<String> {
    (code == 403).then(|| {
        "Mistral has no budget to show for this key (HTTP 403) — its owner may have no seat \
         on the plan; ask your organization's admin"
            .into()
    })
}

#[derive(Deserialize)]
struct BudgetResponse {
    vibe_budget: Budget,
    api_budget: Budget,
}

#[derive(Deserialize)]
struct Budget {
    /// 0–100, of the billing period.
    usage_percentage: f64,
    initial_budget: f64,
    currency: Option<String>,
    reset_at: DateTime<Utc>,
    /// Usage beyond the budget is billed instead of refused (Vibe only).
    #[serde(default)]
    payg_enabled: bool,
    #[serde(default)]
    windows: Vec<Window>,
}

/// A limit inside the billing period (`5h`, `week`), or the period itself (`month`).
#[derive(Deserialize)]
struct Window {
    name: String,
    usage_percentage: f64,
    used: Option<f64>,
    amount: Option<f64>,
    /// Null until the first request starts the window.
    resets_at: Option<DateTime<Utc>>,
}

impl Budget {
    /// "120.00 / 300.00 EUR", as far as the numbers are known.
    fn detail(&self, used: Option<f64>, amount: Option<f64>) -> Option<String> {
        let currency = self.currency.as_deref()?;
        match (used, amount) {
            (Some(u), Some(a)) => Some(format!("{u:.2} / {a:.2} {currency}")),
            (None, Some(a)) => Some(format!("of {a:.2} {currency}")),
            _ => None,
        }
    }

    fn add_meters(&self, name: &str, usage: &mut Usage) {
        // Nothing to spend on this plan (the free one has no API usage): no limit to show.
        if self.initial_budget <= 0.0 {
            return;
        }
        let mut inner: Vec<(Option<i64>, Meter)> = self
            .windows
            .iter()
            .filter(|w| w.name != "month")
            .map(|w| {
                let (label, secs) = match w.name.as_str() {
                    "5h" => ("5-hour", Some(5 * HOUR)),
                    "week" => ("Weekly", Some(WEEK)),
                    other => (other, None),
                };
                let meter = Meter::percent(
                    format!("{name} {label}"),
                    w.usage_percentage,
                    self.detail(w.used, w.amount),
                    w.resets_at,
                )
                .window(secs);
                (secs, meter)
            })
            .collect();
        // Shortest window first, like the other providers.
        inner.sort_by_key(|(secs, _)| secs.unwrap_or(i64::MAX));
        usage.meters.extend(inner.into_iter().map(|(_, m)| m));

        let used = self
            .windows
            .iter()
            .find(|w| w.name == "month")
            .and_then(|w| w.used);
        let month = self
            .reset_at
            .checked_sub_months(Months::new(1))
            .map(|start| (self.reset_at - start).num_seconds());
        usage.meters.push(
            Meter::percent(
                format!("{name} Monthly"),
                self.usage_percentage,
                self.detail(used, Some(self.initial_budget)),
                Some(self.reset_at),
            )
            .window(month),
        );
        if self.payg_enabled && self.usage_percentage >= 100.0 {
            usage.note(
                NoteLevel::Info,
                format!("{name} budget used up — further usage is billed pay-as-you-go"),
            );
        }
    }
}

fn build_usage(resp: BudgetResponse) -> Usage {
    let mut usage = Usage::default();
    resp.vibe_budget.add_meters("Vibe", &mut usage);
    resp.api_budget.add_meters("API", &mut usage);
    if usage.meters.is_empty() {
        usage.note(NoteLevel::Info, "no budget on this plan");
    }
    usage
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{MeterKind, DAY};
    use chrono::TimeZone;

    fn usage(raw: &str) -> Usage {
        build_usage(serde_json::from_str(raw).unwrap())
    }

    type Row<'a> = (
        &'a str,
        f64,
        Option<&'a str>,
        Option<DateTime<Utc>>,
        Option<i64>,
    );

    fn rows(u: &Usage) -> Vec<Row<'_>> {
        u.meters
            .iter()
            .map(|m| match &m.kind {
                MeterKind::Percent {
                    used_percent,
                    detail,
                    resets_at,
                    window_secs,
                } => (
                    m.label.as_str(),
                    *used_percent,
                    detail.as_deref(),
                    *resets_at,
                    *window_secs,
                ),
                other => panic!("unexpected {other:?}"),
            })
            .collect()
    }

    #[test]
    fn budgets_and_windows() {
        // Built from the example values in the API reference.
        let u = usage(
            r#"{
            "vibe_budget": {"usage_percentage": 40.0, "initial_budget": 300.0,
                "currency": "EUR", "reset_at": "2027-01-01T00:00:00Z", "payg_enabled": false,
                "windows": [
                    {"name": "month", "counts_for": "customer", "amount": 300.0, "used": 120.0,
                     "usage_percentage": 40.0, "resets_at": "2027-01-01T00:00:00Z"},
                    {"name": "week", "counts_for": "user", "amount": 100.0, "used": 25.0,
                     "usage_percentage": 25.0, "resets_at": "2026-12-14T09:00:00Z"},
                    {"name": "5h", "counts_for": "user", "amount": null, "used": null,
                     "usage_percentage": 0.0, "resets_at": null}]},
            "api_budget": {"usage_percentage": 42.5, "initial_budget": 300.0,
                "currency": "EUR", "reset_at": "2027-01-01T00:00:00Z"}}"#,
        );
        let month_end = Utc.with_ymd_and_hms(2027, 1, 1, 0, 0, 0).unwrap();
        let week_end = Utc.with_ymd_and_hms(2026, 12, 14, 9, 0, 0).unwrap();
        assert_eq!(
            rows(&u),
            [
                ("Vibe 5-hour", 0.0, None, None, Some(5 * HOUR)),
                (
                    "Vibe Weekly",
                    25.0,
                    Some("25.00 / 100.00 EUR"),
                    Some(week_end),
                    Some(WEEK)
                ),
                (
                    "Vibe Monthly",
                    40.0,
                    Some("120.00 / 300.00 EUR"),
                    Some(month_end),
                    Some(31 * DAY)
                ),
                (
                    "API Monthly",
                    42.5,
                    Some("of 300.00 EUR"),
                    Some(month_end),
                    Some(31 * DAY)
                ),
            ]
        );
        assert!(u.notes.is_empty());
    }

    #[test]
    fn a_plan_without_api_budget_shows_only_vibe() {
        let u = usage(
            r#"{
            "vibe_budget": {"usage_percentage": 100, "initial_budget": 10, "currency": "USD",
                "reset_at": "2026-12-01T00:00:00Z", "payg_enabled": true},
            "api_budget": {"usage_percentage": 0, "initial_budget": 0, "currency": null,
                "reset_at": "2026-12-01T00:00:00Z"}}"#,
        );
        assert_eq!(rows(&u).len(), 1);
        assert_eq!(rows(&u)[0].0, "Vibe Monthly");
        assert_eq!(u.notes.len(), 1);
        assert!(u.notes[0].text.contains("pay-as-you-go"));
    }

    #[test]
    fn no_budget_at_all_is_a_note() {
        let none = r#"{"usage_percentage": 0, "initial_budget": 0, "currency": null,
            "reset_at": "2026-12-01T00:00:00Z"}"#;
        let u = usage(&format!(
            r#"{{"vibe_budget": {none}, "api_budget": {none}}}"#
        ));
        assert!(u.meters.is_empty());
        assert_eq!(u.notes[0].level, NoteLevel::Info);
    }

    #[test]
    fn a_changed_format_is_an_error() {
        assert!(serde_json::from_str::<BudgetResponse>(r#"{"budgets": []}"#).is_err());
    }

    #[test]
    fn only_403_has_its_own_message() {
        assert!(status_message(403).unwrap().contains("no budget"));
        assert_eq!(status_message(401), None);
        assert_eq!(status_message(500), None);
    }
}
