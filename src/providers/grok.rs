//! Grok (SuperGrok / Grok Build) usage allowance, read with the login the Grok CLI stores.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use serde::Deserialize;

use super::{env_nonempty, read_credentials_file, title_case, Ctx};
use crate::cmd::{self, RunError};
use crate::http;
use crate::model::{FetchError, Meter, MeterKind, Usage, DAY, WEEK};

/// The endpoint behind the CLI's `/usage` modal.
const BILLING_URL: &str = "https://cli-chat-proxy.grok.com/v1/billing?format=credits";
/// Account details, including the subscription tier shown in the header.
const USER_URL: &str = "https://cli-chat-proxy.grok.com/v1/user?include=subscription";
const REAUTH_HINT: &str = "run `grok login`";
/// Logins this close to expiry are renewed first so they cannot lapse mid-request.
const RENEW_MARGIN: TimeDelta = TimeDelta::minutes(2);

/// `auth.json` maps "<issuer>::<client id>" to a login.
#[derive(Deserialize)]
struct Login {
    #[serde(default)]
    key: String,
    expires_at: Option<DateTime<Utc>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UserResponse {
    subscription_tier: Option<String>,
}

#[derive(Deserialize)]
struct BillingResponse {
    config: Option<BillingConfig>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BillingConfig {
    current_period: Option<Period>,
    credit_usage_percent: Option<f64>,
    #[serde(default)]
    product_usage: Vec<ProductUsage>,
    on_demand_cap: Option<Cents>,
    on_demand_used: Option<Cents>,
    prepaid_balance: Option<Cents>,
    /// Anything else, to tell a renamed field from an omitted zero.
    #[serde(flatten)]
    other: serde_json::Map<String, serde_json::Value>,
}

#[derive(Deserialize)]
struct Period {
    #[serde(rename = "type")]
    kind: Option<String>,
    start: Option<DateTime<Utc>>,
    end: Option<DateTime<Utc>>,
}

impl Period {
    /// Exact length when both ends are known, else the nominal length of its type.
    fn window_secs(&self) -> Option<i64> {
        if let (Some(start), Some(end)) = (self.start, self.end) {
            let secs = (end - start).num_seconds();
            if secs > 0 {
                return Some(secs);
            }
        }
        let kind = self.kind.as_deref()?.to_ascii_uppercase();
        if kind.ends_with("_WEEKLY") {
            Some(WEEK)
        } else if kind.ends_with("_DAILY") {
            Some(DAY)
        } else if kind.ends_with("_MONTHLY") {
            let end = self.end?;
            Some((end - end.checked_sub_months(chrono::Months::new(1))?).num_seconds())
        } else {
            None
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProductUsage {
    product: Option<String>,
    usage_percent: Option<f64>,
}

/// xAI billing amounts: `{"val": 1234}` in US cents (sometimes as a string).
#[derive(Deserialize)]
struct Cents {
    val: Option<serde_json::Value>,
}

impl Cents {
    fn dollars(&self) -> f64 {
        let cents = match &self.val {
            Some(serde_json::Value::Number(n)) => n.as_f64(),
            Some(serde_json::Value::String(s)) => super::parse_amount(s),
            _ => None,
        };
        cents.filter(|c| c.is_finite()).unwrap_or(0.0) / 100.0
    }
}

pub fn fetch(ctx: &Ctx) -> Result<Usage, FetchError> {
    let login = read_login()?;
    let mut rejected = None;
    if !login.expires_within(RENEW_MARGIN) {
        match query(ctx, &login) {
            Err(FetchError::Failed(msg)) if msg.starts_with(http::AUTH_REJECTED) => {
                rejected = Some(login.key);
            }
            result => return result,
        }
    }
    // The access token only lives a few hours. Let the Grok CLI renew it with its stored
    // refresh token, so aiu never writes (or races the CLI on) its credentials file.
    query(ctx, &renew_login(ctx.timeout, rejected.as_deref())?)
}

impl Login {
    fn expires_within(&self, margin: TimeDelta) -> bool {
        // Not `t - margin`: that overflows (panics) on an absurd date in the file.
        self.expires_at.is_some_and(|t| t <= Utc::now() + margin)
    }
}

/// Any authenticated `grok` command refreshes `auth.json`; `grok models` is the cheapest.
/// `rejected` is a token the server already turned down: getting it back is no renewal.
///
/// Only one aiu process renews at a time (the menu-bar app, a terminal run and a status
/// bar's background refresh may all find the token expiring at once): the others wait,
/// then use what the first one got, so the Grok CLI never sees parallel refreshes from aiu.
fn renew_login(timeout: Duration, rejected: Option<&str>) -> Result<Login, FetchError> {
    let failed = |why: String| {
        FetchError::Failed(format!(
            "Grok login has expired and could not be renewed ({why}) — {REAUTH_HINT}"
        ))
    };
    let renewed_meanwhile = || {
        read_login()
            .ok()
            .filter(|l| rejected.is_none_or(|key| key != l.key) && !l.expires_within(RENEW_MARGIN))
    };
    let _lock = match renew_lock(timeout) {
        Some(lock) => lock,
        // Another aiu is renewing and took too long: use its result if there is one.
        None => {
            return renewed_meanwhile()
                .ok_or_else(|| failed("another aiu process is renewing it".into()))
        }
    };
    if let Some(login) = renewed_meanwhile() {
        return Ok(login);
    }
    let out = cmd::run("grok", &["models"], timeout).map_err(|e| match e {
        RunError::NotFound => failed("`grok` is not on PATH".into()),
        RunError::TimedOut => failed("`grok models` timed out".into()),
        RunError::Other(e) => failed(format!("cannot run `grok`: {e}")),
    })?;
    let login = read_login()?;
    let unchanged = rejected.is_some_and(|key| key == login.key);
    if unchanged || login.expires_within(TimeDelta::zero()) {
        let why = match (out.last_error_line(), out.success()) {
            ("", true) if unchanged => "the Grok CLI kept the rejected token".to_string(),
            ("", true) => "the refresh token was not accepted".to_string(),
            ("", false) => format!("`grok models` exited with {}", out.code.unwrap_or(-1)),
            (line, _) => line.to_string(),
        };
        return Err(failed(why));
    }
    Ok(login)
}

/// An exclusive lock on `grok-renew.lock` in aiu's cache, waiting up to `timeout`; `None`
/// if another process still holds it then. `Some(None)` when no lock can be made at all
/// (no cache directory): renewing unlocked beats not renewing.
fn renew_lock(timeout: Duration) -> Option<Option<std::fs::File>> {
    let Some(dir) = crate::paths::cache_dir() else {
        return Some(None);
    };
    let _ = crate::paths::create_private_dir(&dir);
    let Ok(file) = crate::paths::create_private(&dir.join("grok-renew.lock")) else {
        return Some(None);
    };
    let until = std::time::Instant::now() + timeout;
    loop {
        match file.try_lock() {
            Ok(()) => return Some(Some(file)),
            Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(std::fs::TryLockError::WouldBlock) => return None,
            Err(std::fs::TryLockError::Error(_)) => return Some(None),
        }
    }
}

fn query(ctx: &Ctx, login: &Login) -> Result<Usage, FetchError> {
    let client = ctx.client()?;
    let get = |url| {
        client
            .get(url)
            .bearer_auth(&login.key)
            .header("Accept", "application/json")
    };
    // The tier is cosmetic: fetch it alongside the usage and ignore it if it fails.
    let (billing, user) = std::thread::scope(|scope| {
        let user = scope.spawn(|| http::send_json::<UserResponse>(get(USER_URL), REAUTH_HINT));
        let billing = http::send_json::<BillingResponse>(get(BILLING_URL), REAUTH_HINT);
        (billing, user.join().ok().and_then(Result::ok))
    });

    let config = billing?
        .config
        .ok_or_else(|| FetchError::Failed("no billing data for this account".into()))?;
    let mut usage = build_usage(config)?;
    usage.plan = user
        .and_then(|u| u.subscription_tier)
        .as_deref()
        .and_then(tier_label);
    Ok(usage)
}

/// "GrokPro" -> "Pro", "SuperGrokHeavy" -> "SuperGrok Heavy" (the header already says "Grok").
fn tier_label(tier: &str) -> Option<String> {
    let tier = tier.trim();
    if tier.is_empty() || tier.eq_ignore_ascii_case("none") || tier.eq_ignore_ascii_case("free") {
        return None;
    }
    let mut words: Vec<String> = Vec::new();
    for c in tier.chars() {
        match words.last_mut() {
            Some(word) if !c.is_uppercase() => word.push(c),
            _ => words.push(c.to_string()),
        }
    }
    let label = words.join(" ").replace("Super Grok", "SuperGrok");
    Some(label.strip_prefix("Grok ").unwrap_or(&label).to_string())
}

fn auth_path() -> Option<PathBuf> {
    let home = match env_nonempty("GROK_HOME") {
        Some(dir) => PathBuf::from(dir),
        None => dirs::home_dir()?.join(".grok"),
    };
    Some(home.join("auth.json"))
}

pub(super) fn stores() -> Vec<super::Store> {
    auth_path().map(super::Store::File).into_iter().collect()
}

fn read_login() -> Result<Login, FetchError> {
    let path = auth_path()
        .ok_or_else(|| FetchError::NotConfigured("cannot determine home directory".into()))?;
    let raw = read_credentials_file(&path)?;
    freshest_login(&raw)
        .map_err(|e| {
            FetchError::Failed(format!(
                "cannot parse {}: {}",
                path.display(),
                http::json_error(&e)
            ))
        })?
        .ok_or_else(|| FetchError::NotConfigured("Grok CLI is not logged in".into()))
}

/// Several logins can coexist (e.g. after switching accounts). Prefer one that is still
/// valid (or has no expiry), then the one that expires last.
fn freshest_login(raw: &str) -> serde_json::Result<Option<Login>> {
    let logins: HashMap<String, Login> = serde_json::from_str(raw)?;
    let now = Utc::now();
    Ok(logins
        .into_values()
        .filter(|l| !l.key.is_empty())
        .max_by_key(|l| {
            (
                l.expires_at.is_none_or(|t| t > now),
                l.expires_at.unwrap_or(DateTime::<Utc>::MAX_UTC),
            )
        }))
}

fn build_usage(config: BillingConfig) -> Result<Usage, FetchError> {
    let mut usage = Usage::default();
    // Zero values are omitted, so a fresh period has no `creditUsagePercent` at all. But a
    // percent under another name means the format changed: that is no 0 %.
    if config.credit_usage_percent.is_none()
        && config
            .other
            .keys()
            .any(|k| k.to_ascii_lowercase().contains("percent"))
    {
        return Err(FetchError::Failed(
            "Grok's billing answer has a format aiu doesn't know — aiu needs an update".into(),
        ));
    }

    let period = config.current_period.as_ref();
    let resets_at = period.and_then(|p| p.end);
    let window = period.and_then(Period::window_secs);
    let label = period
        .and_then(|p| p.kind.as_deref())
        .map(period_label)
        .unwrap_or_else(|| "Usage".into());

    if let Some(pct) = config
        .credit_usage_percent
        .or(period.is_some().then_some(0.0))
    {
        usage
            .meters
            .push(Meter::percent(label.clone(), pct, None, resets_at).window(window));
    }
    // A per-product split only adds information when there is more than one product.
    if config.product_usage.len() > 1 {
        for p in &config.product_usage {
            if let (Some(name), Some(pct)) = (&p.product, p.usage_percent) {
                usage.meters.push(
                    Meter::percent(format!("{label} {name}"), pct, None, resets_at).window(window),
                );
            }
        }
    }

    let cap = config
        .on_demand_cap
        .as_ref()
        .map(Cents::dollars)
        .unwrap_or(0.0);
    if cap > 0.0 {
        let used = config
            .on_demand_used
            .as_ref()
            .map(Cents::dollars)
            .unwrap_or(0.0);
        usage.meters.push(Meter::percent(
            "On-demand",
            used / cap * 100.0,
            Some(format!("${used:.2} / ${cap:.2}")),
            None,
        ));
    }
    let prepaid = config
        .prepaid_balance
        .as_ref()
        .map(Cents::dollars)
        .unwrap_or(0.0);
    if prepaid != 0.0 {
        usage.meters.push(Meter {
            label: "Prepaid".into(),
            kind: MeterKind::Balance {
                amount: prepaid,
                currency: "USD".into(),
                detail: None,
            },
        });
    }

    Ok(usage)
}

/// "USAGE_PERIOD_TYPE_WEEKLY" -> "Weekly".
fn period_label(kind: &str) -> String {
    let name = kind.rsplit('_').next().unwrap_or(kind).to_lowercase();
    match name.as_str() {
        "" | "unspecified" => "Usage".into(),
        other => title_case(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_live_shape() {
        let raw = r#"{"config":{"currentPeriod":{"type":"USAGE_PERIOD_TYPE_WEEKLY","start":"2026-10-13T16:36:46.164306+00:00","end":"2026-10-20T16:36:46.164306+00:00"},
            "creditUsagePercent":4.0,"onDemandCap":{"val":0},"onDemandUsed":{"val":0},
            "productUsage":[{"product":"GrokBuild","usagePercent":4.0}],"isUnifiedBillingUser":true,
            "prepaidBalance":{"val":0},"topUpMethod":"TOP_UP_METHOD_SAVED_PAYMENT_METHOD"}}"#;
        let resp: BillingResponse = serde_json::from_str(raw).unwrap();
        let usage = build_usage(resp.config.unwrap()).unwrap();
        assert_eq!(usage.meters.len(), 1);
        assert_eq!(usage.meters[0].label, "Weekly");
        match &usage.meters[0].kind {
            MeterKind::Percent {
                used_percent,
                resets_at,
                window_secs,
                ..
            } => {
                assert_eq!(*used_percent, 4.0);
                assert_eq!(*window_secs, Some(7 * 86_400));
                assert_eq!(
                    resets_at.unwrap().to_rfc3339(),
                    "2026-10-20T16:36:46.164306+00:00"
                );
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn shows_products_on_demand_and_prepaid() {
        let raw = r#"{"currentPeriod":{"type":"USAGE_PERIOD_TYPE_MONTHLY"},"creditUsagePercent":50,
            "productUsage":[{"product":"GrokBuild","usagePercent":30},{"product":"Imagine","usagePercent":20}],
            "onDemandCap":{"val":"5000"},"onDemandUsed":{"val":1250},"prepaidBalance":{"val":999}}"#;
        let usage = build_usage(serde_json::from_str(raw).unwrap()).unwrap();
        let labels: Vec<_> = usage.meters.iter().map(|m| m.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Monthly",
                "Monthly GrokBuild",
                "Monthly Imagine",
                "On-demand",
                "Prepaid"
            ]
        );
        match &usage.meters[3].kind {
            MeterKind::Percent {
                used_percent,
                detail,
                ..
            } => {
                assert_eq!(*used_percent, 25.0);
                assert_eq!(detail.as_deref(), Some("$12.50 / $50.00"));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn fresh_period_shows_zero() {
        let raw = r#"{"currentPeriod":{"type":"USAGE_PERIOD_TYPE_WEEKLY","end":"2026-10-27T16:36:46Z"},
            "onDemandCap":{"val":0},"prepaidBalance":{"val":0}}"#;
        let usage = build_usage(serde_json::from_str(raw).unwrap()).unwrap();
        assert_eq!(usage.meters.len(), 1);
        assert!(matches!(
            usage.meters[0].kind,
            MeterKind::Percent { used_percent, .. } if used_percent == 0.0
        ));
        assert!(build_usage(serde_json::from_str("{}").unwrap())
            .unwrap()
            .meters
            .is_empty());
        // A renamed percent is a format change, not a fresh period.
        let renamed =
            r#"{"currentPeriod":{"type":"USAGE_PERIOD_TYPE_WEEKLY"},"usagePercentage":40}"#;
        assert!(build_usage(serde_json::from_str(renamed).unwrap()).is_err());
    }

    #[test]
    fn period_lengths() {
        let p: Period = serde_json::from_str(
            r#"{"type":"USAGE_PERIOD_TYPE_MONTHLY","end":"2026-03-01T00:00:00Z"}"#,
        )
        .unwrap();
        assert_eq!(p.window_secs(), Some(28 * 86_400));
        let p: Period = serde_json::from_str(r#"{"type":"USAGE_PERIOD_TYPE_WEEKLY"}"#).unwrap();
        assert_eq!(p.window_secs(), Some(7 * 86_400));
        assert_eq!(
            Cents {
                val: Some("NaN".into())
            }
            .dollars(),
            0.0
        );
    }

    #[test]
    fn only_one_renewal_at_a_time() {
        let first = renew_lock(Duration::from_secs(1))
            .expect("free")
            .expect("lockable");
        assert!(
            renew_lock(Duration::from_millis(200)).is_none(),
            "a second renewal must wait"
        );
        drop(first);
        assert!(renew_lock(Duration::from_millis(200)).is_some());
    }

    #[test]
    fn tier_labels() {
        assert_eq!(tier_label("GrokPro").as_deref(), Some("Pro"));
        assert_eq!(
            tier_label("SuperGrokHeavy").as_deref(),
            Some("SuperGrok Heavy")
        );
        assert_eq!(tier_label("SuperGrok").as_deref(), Some("SuperGrok"));
        assert_eq!(tier_label(""), None);
        assert_eq!(tier_label("None"), None);
    }

    #[test]
    fn renews_shortly_before_expiry() {
        let at = |mins| Login {
            key: "k".into(),
            expires_at: Some(Utc::now() + TimeDelta::minutes(mins)),
        };
        assert!(at(-1).expires_within(RENEW_MARGIN));
        assert!(at(1).expires_within(RENEW_MARGIN));
        assert!(!at(10).expires_within(RENEW_MARGIN));
        assert!(!Login {
            key: "k".into(),
            expires_at: None
        }
        .expires_within(RENEW_MARGIN));
    }

    #[test]
    fn picks_freshest_login() {
        let raw = r#"{"https://auth.x.ai::a":{"key":"old","expires_at":"2026-01-01T00:00:00Z"},
                      "https://auth.x.ai::b":{"key":"new","expires_at":"2026-10-17T17:06:56.614640Z","email":"x"},
                      "https://auth.x.ai::c":{"key":"","expires_at":"2030-01-01T00:00:00Z"}}"#;
        assert_eq!(freshest_login(raw).unwrap().unwrap().key, "new");
        let no_expiry =
            r#"{"a":{"key":"dated","expires_at":"2000-01-01T00:00:00Z"},"b":{"key":"undated"}}"#;
        assert_eq!(freshest_login(no_expiry).unwrap().unwrap().key, "undated");
        assert!(freshest_login("{}").unwrap().is_none());
    }
}
