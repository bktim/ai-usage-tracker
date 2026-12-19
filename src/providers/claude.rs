//! Claude subscription limits (Pro / Max / Team), read with the OAuth login Claude Code stores.

use std::fs;
use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::Deserialize;

use super::{title_case, Ctx};
use crate::http;
use crate::model::{FetchError, Meter, NoteLevel, Usage, HOUR, WEEK};

const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
const OAUTH_BETA: &str = "oauth-2025-04-20";
#[cfg(target_os = "macos")]
const KEYCHAIN_SERVICE: &str = "Claude Code-credentials";
const REAUTH_HINT: &str = "open Claude Code to refresh the login, or run /login";

#[derive(Deserialize)]
struct CredentialsFile {
    #[serde(rename = "claudeAiOauth")]
    oauth: Option<OAuthCredentials>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OAuthCredentials {
    access_token: String,
    /// Milliseconds since the Unix epoch.
    #[serde(default)]
    expires_at: Option<i64>,
    #[serde(default)]
    scopes: Vec<String>,
    #[serde(default)]
    subscription_type: Option<String>,
    #[serde(default)]
    rate_limit_tier: Option<String>,
}

#[derive(Deserialize)]
struct UsageResponse {
    five_hour: Option<Window>,
    seven_day: Option<Window>,
    seven_day_opus: Option<Window>,
    seven_day_sonnet: Option<Window>,
    seven_day_oauth_apps: Option<Window>,
    extra_usage: Option<ExtraUsage>,
}

#[derive(Deserialize)]
struct Window {
    utilization: Option<f64>,
    resets_at: Option<DateTime<Utc>>,
}

/// Pay-as-you-go overage. Credit amounts are in cents.
#[derive(Deserialize)]
struct ExtraUsage {
    #[serde(default)]
    is_enabled: bool,
    monthly_limit: Option<f64>,
    used_credits: Option<f64>,
    utilization: Option<f64>,
}

pub fn fetch(ctx: &Ctx) -> Result<Usage, FetchError> {
    let client = &ctx.client;
    let creds = load_credentials(ctx)?;

    if let Some(expires_ms) = creds.expires_at {
        if expires_ms <= Utc::now().timestamp_millis() {
            return Err(FetchError::Failed(format!(
                "Claude Code login has expired — {REAUTH_HINT}"
            )));
        }
    }
    if !creds.scopes.is_empty() && !creds.scopes.iter().any(|s| s == "user:profile") {
        return Err(FetchError::Failed(
            "Claude Code token lacks the user:profile scope — run /login in Claude Code".into(),
        ));
    }

    let resp: UsageResponse = http::send_json(
        client
            .get(USAGE_URL)
            .bearer_auth(&creds.access_token)
            .header("anthropic-beta", OAUTH_BETA)
            .header("Accept", "application/json"),
        REAUTH_HINT,
    )?;

    Ok(build_usage(
        resp,
        plan_label(
            creds.subscription_type.as_deref(),
            creds.rate_limit_tier.as_deref(),
        ),
    ))
}

fn build_usage(resp: UsageResponse, plan: Option<String>) -> Usage {
    let mut usage = Usage {
        plan,
        ..Usage::default()
    };

    let windows = [
        ("5-hour", 5 * HOUR, resp.five_hour),
        ("Weekly", WEEK, resp.seven_day),
        ("Weekly Opus", WEEK, resp.seven_day_opus),
        ("Weekly Sonnet", WEEK, resp.seven_day_sonnet),
        ("Weekly apps", WEEK, resp.seven_day_oauth_apps),
    ];
    for (label, secs, window) in windows {
        if let Some(Window {
            utilization: Some(pct),
            resets_at,
        }) = window
        {
            usage
                .meters
                .push(Meter::percent(label, pct, None, resets_at).window(Some(secs)));
        }
    }

    if let Some(extra) = resp.extra_usage.filter(|e| e.is_enabled) {
        let used = extra.used_credits.unwrap_or(0.0) / 100.0;
        match extra.monthly_limit.map(|l| l / 100.0).filter(|l| *l > 0.0) {
            Some(limit) => {
                let pct = extra.utilization.unwrap_or(used / limit * 100.0);
                let detail = format!("${used:.2} / ${limit:.2}");
                usage
                    .meters
                    .push(Meter::percent("Extra usage", pct, Some(detail), None));
            }
            None => usage.note(
                NoteLevel::Info,
                format!("extra usage enabled without a monthly cap (${used:.2} spent)"),
            ),
        }
    }

    usage
}

/// "max" + "default_claude_max_20x" -> "Max 20x".
fn plan_label(subscription: Option<&str>, tier: Option<&str>) -> Option<String> {
    let base = title_case(subscription?);
    let multiplier = tier
        .and_then(|t| t.rsplit('_').next())
        .filter(|m| m.ends_with('x') && m[..m.len() - 1].chars().all(|c| c.is_ascii_digit()));
    Some(match multiplier {
        Some(m) if m.len() > 1 => format!("{base} {m}"),
        _ => base,
    })
}

/// A place Claude Code may have stored its login.
enum Source {
    #[cfg(target_os = "macos")]
    Keychain(String),
    File(PathBuf),
}

impl Source {
    fn describe(&self) -> String {
        match self {
            #[cfg(target_os = "macos")]
            Source::Keychain(service) => format!("keychain item \"{service}\""),
            Source::File(path) => path.display().to_string(),
        }
    }

    /// `Ok(None)` if this source holds nothing; `Err` if it exists but could not be read.
    fn read(&self, _ctx: &Ctx) -> Result<Option<String>, String> {
        match self {
            #[cfg(target_os = "macos")]
            Source::Keychain(service) => super::keychain_password(service, None, _ctx.timeout),
            Source::File(path) => match fs::read_to_string(path) {
                Ok(raw) => Ok(Some(raw)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(format!("cannot read {}: {e}", path.display())),
            },
        }
    }
}

/// Claude Code keeps one login per config dir: on macOS in the keychain (service name
/// suffixed with a hash of CLAUDE_CONFIG_DIR when that is set), elsewhere — or as a
/// fallback — in `<config dir>/.credentials.json`.
fn sources() -> Vec<Source> {
    let config_dir = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty());
    let mut sources = Vec::new();

    #[cfg(target_os = "macos")]
    sources.push(Source::Keychain(keychain_service(config_dir.as_deref())));

    let dir = match config_dir {
        Some(dir) => Some(PathBuf::from(dir)),
        None => dirs::home_dir().map(|h| h.join(".claude")),
    };
    if let Some(dir) = dir {
        sources.push(Source::File(dir.join(".credentials.json")));
    }
    sources
}

pub(super) fn stores() -> Vec<super::Store> {
    sources()
        .into_iter()
        .map(|s| match s {
            #[cfg(target_os = "macos")]
            Source::Keychain(service) => super::Store::keychain(&service, None),
            Source::File(path) => super::Store::File(path),
        })
        .collect()
}

fn load_credentials(ctx: &Ctx) -> Result<OAuthCredentials, FetchError> {
    let mut found = Vec::new();
    let mut problems = Vec::new();
    for source in sources() {
        match source.read(ctx) {
            Ok(None) => {}
            Ok(Some(raw)) => match parse_credentials(&raw) {
                Ok(Some(creds)) => found.push(creds),
                // e.g. only MCP OAuth tokens, or an API-key setup: nothing to show.
                Ok(None) => {}
                Err(e) => problems.push(format!(
                    "cannot parse {}: {}",
                    source.describe(),
                    http::json_error(&e)
                )),
            },
            Err(e) => problems.push(e),
        }
    }

    // If both stores hold a login, prefer one that is still valid (or has no expiry),
    // then the one Claude Code refreshed most recently.
    let now = Utc::now().timestamp_millis();
    let best = found.into_iter().max_by_key(|c| {
        (
            c.expires_at.is_none_or(|t| t > now),
            c.expires_at.unwrap_or(i64::MAX),
        )
    });
    match best {
        Some(creds) => Ok(creds),
        None if problems.is_empty() => Err(FetchError::NotConfigured(
            "no Claude Code login found".into(),
        )),
        None => Err(FetchError::Failed(problems.join("; "))),
    }
}

fn parse_credentials(raw: &str) -> serde_json::Result<Option<OAuthCredentials>> {
    Ok(serde_json::from_str::<CredentialsFile>(raw)?
        .oauth
        .filter(|o| !o.access_token.is_empty()))
}

#[cfg(target_os = "macos")]
fn keychain_service(config_dir: Option<&std::ffi::OsStr>) -> String {
    use sha2::{Digest, Sha256};

    match config_dir {
        Some(dir) => {
            let digest = Sha256::digest(dir.as_encoded_bytes());
            let hex: String = digest.iter().take(4).map(|b| format!("{b:02x}")).collect();
            format!("{KEYCHAIN_SERVICE}-{hex}")
        }
        None => KEYCHAIN_SERVICE.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::MeterKind;

    #[test]
    fn plan_labels() {
        assert_eq!(
            plan_label(Some("max"), Some("default_claude_max_20x")).as_deref(),
            Some("Max 20x")
        );
        assert_eq!(
            plan_label(Some("max"), Some("default_claude_max_5x")).as_deref(),
            Some("Max 5x")
        );
        assert_eq!(
            plan_label(Some("pro"), Some("default_claude_ai")).as_deref(),
            Some("Pro")
        );
        assert_eq!(plan_label(Some("team"), None).as_deref(), Some("Team"));
        assert_eq!(plan_label(None, Some("default_claude_max_5x")), None);
    }

    #[test]
    fn parses_usage_response() {
        let raw = r#"{
            "five_hour": {"utilization": 42.0, "resets_at": "2026-10-17T18:00:00.123456+00:00"},
            "seven_day": {"utilization": 12.5, "resets_at": "2026-10-21T09:00:00+00:00"},
            "seven_day_oauth_apps": null,
            "seven_day_opus": {"utilization": 0.0, "resets_at": null},
            "seven_day_sonnet": null,
            "iguana_necktie": null,
            "extra_usage": {"is_enabled": true, "monthly_limit": 5000, "used_credits": 1234.0, "utilization": null}
        }"#;
        let usage = build_usage(serde_json::from_str(raw).unwrap(), Some("Max 5x".into()));
        let labels: Vec<_> = usage.meters.iter().map(|m| m.label.as_str()).collect();
        assert_eq!(labels, ["5-hour", "Weekly", "Weekly Opus", "Extra usage"]);

        match &usage.meters[0].kind {
            MeterKind::Percent {
                used_percent,
                resets_at,
                ..
            } => {
                assert_eq!(*used_percent, 42.0);
                assert_eq!(
                    resets_at.unwrap().to_rfc3339(),
                    "2026-10-17T18:00:00.123456+00:00"
                );
            }
            other => panic!("unexpected {other:?}"),
        }
        match &usage.meters[3].kind {
            MeterKind::Percent {
                used_percent,
                detail,
                ..
            } => {
                assert!((used_percent - 24.68).abs() < 1e-9);
                assert_eq!(detail.as_deref(), Some("$12.34 / $50.00"));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn disabled_extra_usage_is_hidden() {
        let raw = r#"{"five_hour": null, "seven_day": null,
            "extra_usage": {"is_enabled": false, "monthly_limit": null, "used_credits": null, "utilization": null}}"#;
        let usage = build_usage(serde_json::from_str(raw).unwrap(), None);
        assert!(usage.meters.is_empty());
        assert!(usage.notes.is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn keychain_service_names() {
        assert_eq!(keychain_service(None), "Claude Code-credentials");
        // First 8 hex digits of sha256("/tmp/claude-alt").
        assert_eq!(
            keychain_service(Some(std::ffi::OsStr::new("/tmp/claude-alt"))),
            "Claude Code-credentials-04923786"
        );
    }

    #[test]
    fn parses_credentials_file() {
        let raw = r#"{"claudeAiOauth":{"accessToken":"tok","refreshToken":"r","expiresAt":1760000000000,
            "scopes":["user:inference","user:profile"],"subscriptionType":"max","rateLimitTier":"default_claude_max_20x"}}"#;
        let creds = parse_credentials(raw).unwrap().unwrap();
        assert_eq!(creds.access_token, "tok");
        assert_eq!(creds.expires_at, Some(1760000000000));
        assert!(parse_credentials(r#"{"claudeAiOauth":{"accessToken":""}}"#)
            .unwrap()
            .is_none());
        assert!(parse_credentials(r#"{"mcpOAuth":{}}"#).unwrap().is_none());
        assert!(parse_credentials("not json").is_err());
    }
}
