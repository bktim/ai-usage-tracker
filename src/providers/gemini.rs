//! Gemini CLI quota (Google account sign-in: free tier, Google AI Pro / Ultra, Code Assist),
//! read with the login Gemini CLI keeps in `~/.gemini/oauth_creds.json`, from the same
//! Code Assist API Gemini CLI itself calls (`loadCodeAssist`, `retrieveUserQuota`).
//!
//! With a configured OAuth client, renewal happens in memory only: Google does not rotate refresh
//! tokens, so nothing needs writing back and Gemini CLI's own files stay untouched.

use std::collections::BTreeMap;
use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::Deserialize;

use super::{env_nonempty, Ctx};
use crate::http;
use crate::model::{FetchError, Meter, Usage, DAY};

const REAUTH_HINT: &str = "run `gemini` and sign in with Google again";
const API: &str = "https://cloudcode-pa.googleapis.com/v1internal";
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";

#[derive(Deserialize)]
struct Creds {
    access_token: Option<String>,
    refresh_token: Option<String>,
    /// Milliseconds since the epoch.
    expiry_date: Option<f64>,
}

fn gemini_dir() -> Option<PathBuf> {
    Some(dirs::home_dir()?.join(".gemini"))
}

pub(super) fn stores() -> Vec<super::Store> {
    let Some(dir) = gemini_dir() else {
        return Vec::new();
    };
    vec![
        super::Store::File(dir.join("oauth_creds.json")),
        super::Store::File(dir.join("google_accounts.json")),
        super::Store::keychain("gemini-cli-oauth", Some("main-account")),
    ]
}

pub fn fetch(ctx: &Ctx) -> Result<Usage, FetchError> {
    let dir = gemini_dir()
        .ok_or_else(|| FetchError::NotConfigured("cannot determine home directory".into()))?;
    // Logins by API key or Vertex AI have no subscription quota to show.
    if let Ok(raw) = std::fs::read_to_string(dir.join("settings.json")) {
        let v: serde_json::Value = serde_json::from_str(&raw).unwrap_or_default();
        if let Some(kind) = v["security"]["auth"]["selectedType"].as_str() {
            if matches!(kind, "gemini-api-key" | "api-key" | "vertex-ai") {
                return Err(FetchError::NotConfigured(format!(
                    "Gemini CLI signs in with {kind}, which has no subscription quota"
                )));
            }
        }
    }
    let creds = load_creds(&dir, ctx.timeout)?;
    let token = access_token(ctx, &creds)?;

    let load: LoadResponse = post(ctx, "loadCodeAssist", &token, &load_body())?;
    let project = env_nonempty("GOOGLE_CLOUD_PROJECT")
        .or_else(|| env_nonempty("GOOGLE_CLOUD_PROJECT_ID"))
        .or_else(|| load.project());
    let body = match &project {
        Some(p) => serde_json::json!({ "project": p }),
        None => serde_json::json!({}),
    };
    let quota: QuotaResponse = post(ctx, "retrieveUserQuota", &token, &body)?;
    build_usage(quota, load.current_tier.and_then(|t| t.name))
}

fn load_body() -> serde_json::Value {
    serde_json::json!({
        "metadata": {
            "ideType": "IDE_UNSPECIFIED",
            "platform": "PLATFORM_UNSPECIFIED",
            "pluginType": "GEMINI",
        }
    })
}

/// Gemini CLI's login: `oauth_creds.json` (its default), or on macOS the Keychain item it
/// uses with `GEMINI_FORCE_ENCRYPTED_FILE_STORAGE=true`.
fn load_creds(dir: &std::path::Path, timeout: std::time::Duration) -> Result<Creds, FetchError> {
    let file = super::read_credentials_file(&dir.join("oauth_creds.json"));
    #[cfg(target_os = "macos")]
    if let Err(FetchError::NotConfigured(_)) = &file {
        match super::keychain_password("gemini-cli-oauth", Some("main-account"), timeout) {
            Ok(Some(raw)) => return creds_from_keychain(&raw),
            Ok(None) => {}
            Err(e) => return Err(FetchError::Failed(e)),
        }
    }
    let _ = timeout;
    serde_json::from_str(&file?).map_err(|e| {
        FetchError::Failed(format!(
            "cannot read Gemini CLI's oauth_creds.json: {}",
            http::json_error(&e)
        ))
    })
}

/// `{"serverName":"main-account","token":{"accessToken","refreshToken","expiresAt"},…}`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn creds_from_keychain(raw: &str) -> Result<Creds, FetchError> {
    let v: serde_json::Value = serde_json::from_str(raw).map_err(|e| {
        FetchError::Failed(format!(
            "cannot read Gemini CLI's Keychain login: {}",
            http::json_error(&e)
        ))
    })?;
    let t = &v["token"];
    Ok(Creds {
        access_token: t["accessToken"].as_str().map(str::to_string),
        refresh_token: t["refreshToken"].as_str().map(str::to_string),
        expiry_date: t["expiresAt"].as_f64(),
    })
}

/// The stored access token while it is valid, else a fresh one from the refresh token.
fn access_token(ctx: &Ctx, creds: &Creds) -> Result<String, FetchError> {
    if let Some(t) = stored_token(creds, Utc::now().timestamp_millis() as f64) {
        return Ok(t.to_string());
    }
    let (refresh, id, secret) = renewal_inputs(
        creds,
        env_nonempty("GEMINI_OAUTH_CLIENT_ID"),
        env_nonempty("GEMINI_OAUTH_CLIENT_SECRET"),
    )?;
    #[derive(Deserialize)]
    struct Refreshed {
        access_token: String,
    }
    let resp: Refreshed = http::read_json(http::send_mapped(
        ctx.client()?.post(TOKEN_URL).form(&[
            ("client_id", id.as_str()),
            ("client_secret", secret.as_str()),
            ("refresh_token", refresh),
            ("grant_type", "refresh_token"),
        ]),
        REAUTH_HINT,
        |code| {
            (code == 400)
                .then(|| format!("Gemini CLI login was revoked or expired — {REAUTH_HINT}"))
        },
    )?)?;
    Ok(resp.access_token)
}

/// The stored access token if it stays valid for at least another minute. Needs no OAuth client.
fn stored_token(creds: &Creds, now_ms: f64) -> Option<&str> {
    let valid = creds.expiry_date.is_some_and(|t| t - 60_000.0 > now_ms);
    creds
        .access_token
        .as_deref()
        .filter(|t| valid && !t.is_empty())
}

fn renewal_inputs(
    creds: &Creds,
    id: Option<String>,
    secret: Option<String>,
) -> Result<(&str, String, String), FetchError> {
    let refresh = creds.refresh_token.as_deref().filter(|r| !r.is_empty());
    match (refresh, id, secret) {
        (Some(refresh), Some(id), Some(secret)) => Ok((refresh, id, secret)),
        // Client settings could renew this login; offer them.
        (Some(_), _, _) => Err(FetchError::Failed(format!(
            "Gemini CLI login has expired — {REAUTH_HINT} (or set GEMINI_OAUTH_CLIENT_ID and \
             GEMINI_OAUTH_CLIENT_SECRET to renew it automatically)"
        ))),
        // Without a refresh token, no client configuration can help.
        (None, _, _) => Err(FetchError::Failed(format!(
            "Gemini CLI login has expired — {REAUTH_HINT}"
        ))),
    }
}

fn post<T: serde::de::DeserializeOwned>(
    ctx: &Ctx,
    method: &str,
    token: &str,
    body: &serde_json::Value,
) -> Result<T, FetchError> {
    http::send_json(
        ctx.client()?
            .post(format!("{API}:{method}"))
            .bearer_auth(token)
            .json(body),
        REAUTH_HINT,
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoadResponse {
    current_tier: Option<Tier>,
    /// A project id, or an object holding one.
    cloudaicompanion_project: Option<serde_json::Value>,
}

impl LoadResponse {
    fn project(&self) -> Option<String> {
        let p = self.cloudaicompanion_project.as_ref()?;
        let id = p
            .as_str()
            .or_else(|| p["id"].as_str())
            .or_else(|| p["projectId"].as_str())?;
        (!id.is_empty()).then(|| id.to_string())
    }
}

#[derive(Deserialize)]
struct Tier {
    name: Option<String>,
}

#[derive(Deserialize)]
struct QuotaResponse {
    #[serde(default)]
    buckets: Vec<Bucket>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Bucket {
    remaining_fraction: Option<f64>,
    reset_time: Option<DateTime<Utc>>,
    model_id: Option<String>,
}

/// Model families, most capable first: (label, matches a lower-cased model id).
/// Whether a lower-cased model id belongs to a family.
type Matches = fn(&str) -> bool;

const FAMILIES: [(&str, Matches); 3] = [
    ("Pro", |m| m.contains("pro")),
    ("Flash Lite", |m| m.contains("flash-lite")),
    ("Flash", |m| {
        m.contains("flash") && !m.contains("flash-lite")
    }),
];

fn build_usage(quota: QuotaResponse, tier: Option<String>) -> Result<Usage, FetchError> {
    // Per family: the tightest bucket (least left) and its reset.
    let mut worst: BTreeMap<usize, (f64, Option<DateTime<Utc>>)> = BTreeMap::new();
    for b in &quota.buckets {
        let (Some(model), Some(left)) = (&b.model_id, b.remaining_fraction) else {
            continue;
        };
        if !left.is_finite() {
            continue;
        }
        let model = model.to_lowercase();
        let Some(i) = FAMILIES.iter().position(|(_, f)| f(&model)) else {
            continue;
        };
        let used = ((1.0 - left) * 100.0).clamp(0.0, 100.0);
        let slot = worst.entry(i).or_insert((used, b.reset_time));
        if used > slot.0 {
            *slot = (used, b.reset_time);
        }
    }
    if worst.is_empty() {
        return Err(FetchError::Failed(
            "Gemini returned no quota for this account".into(),
        ));
    }
    Ok(Usage {
        plan: tier,
        meters: worst
            .into_iter()
            // Gemini CLI quotas are daily.
            .map(|(i, (used, reset))| {
                Meter::percent(FAMILIES[i].0, used, None, reset).window(Some(DAY))
            })
            .collect(),
        notes: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::MeterKind;

    #[test]
    fn groups_buckets_by_model_family_keeping_the_tightest() {
        let raw = r#"{"buckets":[
            {"remainingFraction":0.75,"resetTime":"2026-12-14T08:00:00Z","modelId":"gemini-2.5-pro","tokenType":"REQUESTS"},
            {"remainingFraction":0.40,"resetTime":"2026-12-14T08:00:00Z","modelId":"gemini-3-pro-preview","tokenType":"REQUESTS"},
            {"remainingFraction":1.0,"resetTime":"2026-12-14T08:00:00Z","modelId":"gemini-2.5-flash","tokenType":"REQUESTS"},
            {"remainingFraction":0.9,"modelId":"gemini-2.5-flash-lite"},
            {"remainingFraction":0.5,"modelId":"something-else"}
        ]}"#;
        let u = build_usage(
            serde_json::from_str(raw).unwrap(),
            Some("Gemini Code Assist".into()),
        )
        .unwrap();
        let got: Vec<_> = u
            .meters
            .iter()
            .map(|m| match &m.kind {
                MeterKind::Percent { used_percent, .. } => (m.label.as_str(), used_percent.round()),
                _ => panic!(),
            })
            .collect();
        assert_eq!(got, [("Pro", 60.0), ("Flash Lite", 10.0), ("Flash", 0.0)]);
        assert_eq!(u.plan.as_deref(), Some("Gemini Code Assist"));
    }

    #[test]
    fn project_may_be_a_string_or_an_object() {
        let s: LoadResponse =
            serde_json::from_str(r#"{"cloudaicompanionProject":"proj-1"}"#).unwrap();
        assert_eq!(s.project().as_deref(), Some("proj-1"));
        let o: LoadResponse =
            serde_json::from_str(r#"{"cloudaicompanionProject":{"id":"proj-2"},"currentTier":{"id":"standard-tier","name":"Gemini Code Assist"}}"#).unwrap();
        assert_eq!(o.project().as_deref(), Some("proj-2"));
        let none: LoadResponse = serde_json::from_str(r#"{}"#).unwrap();
        assert!(none.project().is_none());
    }

    #[test]
    fn valid_login_needs_no_client_settings() {
        let creds: Creds =
            serde_json::from_str(r#"{"access_token":"a","expiry_date":2000000.0}"#).unwrap();
        assert_eq!(stored_token(&creds, 1_000_000.0), Some("a"));
        // Inside the one-minute safety margin, or past expiry, the token is not used.
        assert_eq!(stored_token(&creds, 1_950_000.0), None);
        assert_eq!(stored_token(&creds, 3_000_000.0), None);
        let no_expiry: Creds = serde_json::from_str(r#"{"access_token":"a"}"#).unwrap();
        assert_eq!(stored_token(&no_expiry, 0.0), None);
    }

    #[test]
    fn expired_login_without_client_gives_actionable_guidance() {
        let creds: Creds = serde_json::from_str(r#"{"refresh_token":"test"}"#).unwrap();
        let Err(FetchError::Failed(msg)) = renewal_inputs(&creds, None, None) else {
            panic!("expected a failure");
        };
        assert!(msg.contains(REAUTH_HINT), "{msg}");
        assert!(msg.contains("GEMINI_OAUTH_CLIENT_ID"), "{msg}");
        assert!(msg.contains("GEMINI_OAUTH_CLIENT_SECRET"), "{msg}");
    }

    #[test]
    fn without_a_refresh_token_only_sign_in_is_suggested() {
        let value = Some("test".to_string());
        for raw in [r#"{}"#, r#"{"refresh_token":""}"#] {
            let creds: Creds = serde_json::from_str(raw).unwrap();
            let Err(FetchError::Failed(msg)) = renewal_inputs(&creds, value.clone(), value.clone())
            else {
                panic!("expected a failure for {raw}");
            };
            assert!(msg.contains(REAUTH_HINT), "{msg}");
            assert!(!msg.contains("GEMINI_OAUTH_CLIENT"), "{msg}");
        }
    }

    #[test]
    fn renewal_requires_both_client_settings() {
        let creds: Creds = serde_json::from_str(r#"{"refresh_token":"test"}"#).unwrap();
        let value = Some("test".to_string());
        assert!(renewal_inputs(&creds, None, None).is_err());
        assert!(renewal_inputs(&creds, value.clone(), None).is_err());
        assert!(renewal_inputs(&creds, None, value.clone()).is_err());
        assert!(renewal_inputs(&creds, value.clone(), value).is_ok());
    }

    #[test]
    fn no_buckets_is_an_error() {
        assert!(build_usage(serde_json::from_str(r#"{}"#).unwrap(), None).is_err());
    }

    #[test]
    fn reads_the_keychain_format() {
        let c = creds_from_keychain(
            r#"{"serverName":"main-account","token":{"accessToken":"a","refreshToken":"r","tokenType":"Bearer","expiresAt":1765000000000},"updatedAt":1}"#,
        )
        .unwrap();
        assert_eq!(c.access_token.as_deref(), Some("a"));
        assert_eq!(c.refresh_token.as_deref(), Some("r"));
        assert_eq!(c.expiry_date, Some(1765000000000.0));
    }
}
