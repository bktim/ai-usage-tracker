//! ChatGPT / Codex rate limits, read with the ChatGPT login the Codex CLI stores.

use std::path::PathBuf;

use serde::Deserialize;

use super::{
    env_nonempty, in_seconds, parse_amount, read_credentials_file, title_case, unix_to_utc, Ctx,
};
use crate::http;
use crate::model::{FetchError, Meter, MeterKind, NoteLevel, Usage};

const USAGE_URL: &str = "https://chatgpt.com/backend-api/wham/usage";
const REAUTH_HINT: &str = "run `codex login` (or start `codex` once to refresh the token)";

#[derive(Deserialize)]
struct AuthFile {
    tokens: Option<AuthTokens>,
}

#[derive(Deserialize)]
struct AuthTokens {
    #[serde(default)]
    access_token: String,
    account_id: Option<String>,
}

#[derive(Deserialize)]
struct UsageResponse {
    plan_type: Option<String>,
    rate_limit: Option<RateLimit>,
    code_review_rate_limit: Option<RateLimit>,
    #[serde(default)]
    additional_rate_limits: Option<Vec<AdditionalRateLimit>>,
    credits: Option<Credits>,
}

#[derive(Deserialize)]
struct RateLimit {
    #[serde(default)]
    limit_reached: bool,
    primary_window: Option<Window>,
    secondary_window: Option<Window>,
}

#[derive(Deserialize)]
struct AdditionalRateLimit {
    limit_name: Option<String>,
    metered_feature: Option<String>,
    rate_limit: Option<RateLimit>,
}

#[derive(Deserialize)]
struct Window {
    used_percent: Option<f64>,
    limit_window_seconds: Option<f64>,
    reset_after_seconds: Option<f64>,
    reset_at: Option<i64>,
}

#[derive(Deserialize)]
struct Credits {
    #[serde(default)]
    has_credits: bool,
    #[serde(default)]
    unlimited: bool,
    balance: Option<String>,
}

pub fn fetch(ctx: &Ctx) -> Result<Usage, FetchError> {
    let tokens = read_tokens(ctx)?;
    let client = ctx.client()?;

    let mut req = client
        .get(USAGE_URL)
        .bearer_auth(&tokens.access_token)
        .header("Accept", "application/json");
    // Selects the workspace for Team / Enterprise members.
    let account = tokens
        .account_id
        .filter(|a| !a.is_empty())
        .or_else(|| jwt_account_id(&tokens.access_token));
    if let Some(account) = &account {
        req = req.header("ChatGPT-Account-Id", account);
    }

    let resp: UsageResponse = http::send_json(req, REAUTH_HINT)?;
    Ok(build_usage(resp))
}

fn codex_home() -> Option<PathBuf> {
    match env_nonempty("CODEX_HOME") {
        Some(home) => Some(PathBuf::from(home)),
        None => dirs::home_dir().map(|h| h.join(".codex")),
    }
}

pub(super) fn stores() -> Vec<super::Store> {
    let Some(home) = codex_home() else {
        return Vec::new();
    };
    vec![
        super::Store::File(home.join("auth.json")),
        #[cfg(target_os = "macos")]
        super::Store::keychain(KEYCHAIN_SERVICE, Some(&keychain_account(&home))),
    ]
}

fn read_tokens(_ctx: &Ctx) -> Result<AuthTokens, FetchError> {
    let home = codex_home()
        .ok_or_else(|| FetchError::NotConfigured("cannot determine home directory".into()))?;
    // With `cli_auth_credentials_store = "keyring"` (or "auto") the Codex CLI keeps the
    // auth.json document in the keychain instead, and prefers it over the file.
    #[cfg(target_os = "macos")]
    let from_keychain = super::keychain_password(
        KEYCHAIN_SERVICE,
        Some(&keychain_account(&home)),
        _ctx.timeout,
    )
    .map_err(FetchError::Failed)?
    .map(|raw| (raw, format!("keychain item \"{KEYCHAIN_SERVICE}\"")));
    #[cfg(not(target_os = "macos"))]
    let from_keychain: Option<(String, String)> = None;

    let (raw, source) = match from_keychain {
        Some(found) => found,
        None => {
            let path = home.join("auth.json");
            (read_credentials_file(&path)?, path.display().to_string())
        }
    };
    let auth: AuthFile = serde_json::from_str(&raw).map_err(|e| {
        FetchError::Failed(format!("cannot parse {source}: {}", http::json_error(&e)))
    })?;

    match auth.tokens {
        Some(t) if !t.access_token.is_empty() => Ok(t),
        // API-key logins have no ChatGPT plan and therefore no usage limits to show.
        _ => Err(FetchError::NotConfigured(
            "Codex is not signed in with a ChatGPT account".into(),
        )),
    }
}

#[cfg(target_os = "macos")]
const KEYCHAIN_SERVICE: &str = "Codex Auth";

/// The keychain account Codex files its login under: "cli|" and the first 16 hex digits
/// of the SHA-256 of the canonical CODEX_HOME path.
#[cfg(target_os = "macos")]
fn keychain_account(codex_home: &std::path::Path) -> String {
    use sha2::{Digest, Sha256};
    let canonical = codex_home
        .canonicalize()
        .unwrap_or_else(|_| codex_home.to_path_buf());
    let digest = Sha256::digest(canonical.to_string_lossy().as_bytes());
    let hex: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    format!("cli|{hex}")
}

/// Older auth.json files lack `account_id`; the access token carries it as a JWT claim.
fn jwt_account_id(token: &str) -> Option<String> {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use base64::Engine as _;

    let payload = token.split('.').nth(1)?;
    let bytes = URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?;
    let claims: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    claims["https://api.openai.com/auth"]["chatgpt_account_id"]
        .as_str()
        .map(str::to_string)
}

fn build_usage(resp: UsageResponse) -> Usage {
    let mut usage = Usage {
        plan: resp.plan_type.as_deref().map(title_case),
        ..Usage::default()
    };

    if let Some(rl) = &resp.rate_limit {
        push_windows(&mut usage, "", rl);
    }
    if let Some(rl) = &resp.code_review_rate_limit {
        push_windows(&mut usage, "Review ", rl);
    }
    for extra in resp.additional_rate_limits.iter().flatten() {
        let Some(rl) = &extra.rate_limit else {
            continue;
        };
        let name = extra
            .limit_name
            .as_deref()
            .or(extra.metered_feature.as_deref())
            .unwrap_or("Other");
        push_windows(&mut usage, &format!("{name} "), rl);
    }

    if let Some(credits) = resp.credits {
        if credits.unlimited {
            usage.meters.push(Meter {
                label: "Credits".into(),
                kind: MeterKind::Unlimited,
            });
        } else if credits.has_credits {
            if let Some(amount) = credits.balance.as_deref().and_then(parse_amount) {
                usage.meters.push(Meter {
                    label: "Credits".into(),
                    kind: MeterKind::Balance {
                        amount,
                        currency: "credits".into(),
                        detail: None,
                    },
                });
            }
        }
    }

    usage
}

fn push_windows(usage: &mut Usage, prefix: &str, rl: &RateLimit) {
    let windows = [&rl.primary_window, &rl.secondary_window];
    // A full bar already says the limit is reached; only mention it when no bar shows that.
    let shown_full = windows
        .iter()
        .flat_map(|w| w.as_ref()?.used_percent)
        .any(|pct| pct >= 100.0);
    if rl.limit_reached && !shown_full {
        let name = if prefix.is_empty() { "Usage " } else { prefix };
        usage.note(NoteLevel::Warn, format!("{name}limit reached"));
    }
    for w in windows.into_iter().flatten() {
        let Some(pct) = w.used_percent else { continue };
        let resets_at = w
            .reset_at
            .and_then(unix_to_utc)
            .or_else(|| w.reset_after_seconds.and_then(in_seconds));
        let label = format!("{prefix}{}", window_label(w.limit_window_seconds));
        let window = w
            .limit_window_seconds
            .filter(|s| s.is_finite() && *s > 0.0)
            .map(|s| s.round() as i64);
        usage
            .meters
            .push(Meter::percent(label.trim(), pct, None, resets_at).window(window));
    }
}

fn window_label(seconds: Option<f64>) -> String {
    let Some(secs) = seconds.filter(|s| *s > 0.0) else {
        return "Limit".into();
    };
    let secs = secs.round() as u64;
    match secs {
        604_800 => "Weekly".into(),
        86_400 => "Daily".into(),
        s if s % 86_400 == 0 => format!("{}-day", s / 86_400),
        s if s % 3_600 == 0 => format!("{}-hour", s / 3_600),
        s => format!("{}-min", s.div_ceil(60)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
        "plan_type": "plus",
        "rate_limit": {
            "allowed": true, "limit_reached": false,
            "primary_window": {"used_percent": 39, "limit_window_seconds": 18000, "reset_after_seconds": 8977, "reset_at": 1792253320},
            "secondary_window": {"used_percent": 7, "limit_window_seconds": 604800, "reset_after_seconds": 410862, "reset_at": 1792655206}
        },
        "code_review_rate_limit": null,
        "additional_rate_limits": null,
        "credits": {"has_credits": false, "unlimited": false, "balance": "0"}
    }"#;

    #[test]
    fn parses_live_shape() {
        let usage = build_usage(serde_json::from_str(SAMPLE).unwrap());
        assert_eq!(usage.plan.as_deref(), Some("Plus"));
        let labels: Vec<_> = usage.meters.iter().map(|m| m.label.as_str()).collect();
        assert_eq!(labels, ["5-hour", "Weekly"]);
        match &usage.meters[0].kind {
            MeterKind::Percent {
                used_percent,
                resets_at,
                ..
            } => {
                assert_eq!(*used_percent, 39.0);
                assert_eq!(resets_at.unwrap().timestamp(), 1792253320);
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(usage.notes.is_empty());
    }

    #[test]
    fn includes_review_and_additional_limits() {
        let raw = r#"{
            "plan_type": "pro",
            "rate_limit": {"limit_reached": true, "primary_window": {"used_percent": 100, "limit_window_seconds": 18000, "reset_after_seconds": 60}},
            "code_review_rate_limit": {"primary_window": {"used_percent": 3, "limit_window_seconds": 604800}},
            "additional_rate_limits": [{"limit_name": "GPT-6 Pro", "metered_feature": "x", "rate_limit": {"primary_window": {"used_percent": 50, "limit_window_seconds": 86400}}}],
            "credits": {"has_credits": true, "unlimited": false, "balance": "12.5"}
        }"#;
        let usage = build_usage(serde_json::from_str(raw).unwrap());
        let labels: Vec<_> = usage.meters.iter().map(|m| m.label.as_str()).collect();
        assert_eq!(
            labels,
            ["5-hour", "Review Weekly", "GPT-6 Pro Daily", "Credits"]
        );
        // The 100% bar already shows the reached limit.
        assert!(usage.notes.is_empty());
    }

    #[test]
    fn notes_reached_limit_only_when_no_bar_shows_it() {
        let raw = r#"{"rate_limit": {"limit_reached": true,
            "primary_window": {"used_percent": 97, "limit_window_seconds": 18000}}}"#;
        let usage = build_usage(serde_json::from_str(raw).unwrap());
        assert_eq!(usage.notes.len(), 1);
        assert_eq!(usage.notes[0].text, "Usage limit reached");
    }

    #[test]
    fn account_id_from_jwt() {
        use base64::engine::general_purpose::URL_SAFE_NO_PAD;
        use base64::Engine as _;
        let claims = r#"{"https://api.openai.com/auth":{"chatgpt_account_id":"acc-123"}}"#;
        let token = format!("h.{}.sig", URL_SAFE_NO_PAD.encode(claims));
        assert_eq!(jwt_account_id(&token).as_deref(), Some("acc-123"));
        assert_eq!(jwt_account_id("not-a-jwt"), None);
    }

    #[test]
    fn ignores_non_finite_credit_balances() {
        let raw = r#"{"credits": {"has_credits": true, "unlimited": false, "balance": "NaN"}}"#;
        assert!(build_usage(serde_json::from_str(raw).unwrap())
            .meters
            .is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn keychain_account_matches_codex() {
        // sha256("/nonexistent/codex-home") — a path that cannot canonicalize.
        let account = keychain_account(std::path::Path::new("/nonexistent/codex-home"));
        assert_eq!(account, "cli|b5d85b424b15c4d9");
    }

    #[test]
    fn window_labels() {
        assert_eq!(window_label(Some(18000.0)), "5-hour");
        assert_eq!(window_label(Some(604800.0)), "Weekly");
        assert_eq!(window_label(Some(2_592_000.0)), "30-day");
        assert_eq!(window_label(Some(900.0)), "15-min");
        assert_eq!(window_label(None), "Limit");
    }
}
