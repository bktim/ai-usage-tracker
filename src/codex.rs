use std::env;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use serde::Deserialize;

const USAGE_URL: &str = "https://chatgpt.com/backend-api/codex/usage";
const TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug)]
pub enum CodexError {
    NotConfigured(String),
    Api(String),
}

#[derive(Debug)]
pub struct CodexUsage {
    pub plan: String,
    pub primary: Option<RateWindow>,
    pub secondary: Option<RateWindow>,
}

#[derive(Debug)]
pub struct RateWindow {
    pub label: String,
    pub used_percent: f64,
    pub reset_seconds: u64,
    pub window_seconds: u64,
}

#[derive(Deserialize)]
struct AuthFile {
    tokens: AuthTokens,
}

#[derive(Deserialize)]
struct AuthTokens {
    access_token: String,
}

#[derive(Deserialize)]
struct UsageResponse {
    #[serde(default)]
    plan_type: Option<String>,
    rate_limit: Option<RateLimitResponse>,
}

#[derive(Deserialize)]
struct RateLimitResponse {
    primary_window: Option<WindowSnapshot>,
    secondary_window: Option<WindowSnapshot>,
}

#[derive(Deserialize)]
struct WindowSnapshot {
    used_percent: Option<f64>,
    reset_after_seconds: Option<f64>,
    limit_window_seconds: Option<f64>,
}

fn auth_path() -> Option<PathBuf> {
    // 1. CODEX_HOME env override
    if let Ok(codex_home) = env::var("CODEX_HOME") {
        let p = PathBuf::from(codex_home).join("auth.json");
        if p.exists() {
            return Some(p);
        }
    }
    // 2. ~/.codex/auth.json
    if let Some(home) = dirs::home_dir() {
        let p = home.join(".codex").join("auth.json");
        if p.exists() {
            return Some(p);
        }
    }
    None
}

fn read_token() -> Result<String, CodexError> {
    let path = auth_path().ok_or_else(|| {
        CodexError::NotConfigured("~/.codex/auth.json not found (run `codex login`)".into())
    })?;

    let raw = fs::read_to_string(&path).map_err(|e| {
        CodexError::NotConfigured(format!("cannot read {}: {}", path.display(), e))
    })?;

    let auth: AuthFile = serde_json::from_str(&raw).map_err(|e| {
        CodexError::Api(format!("cannot parse {}: {}", path.display(), e))
    })?;

    if auth.tokens.access_token.is_empty() {
        return Err(CodexError::NotConfigured(
            "access_token is empty in auth.json (run `codex login`)".into(),
        ));
    }

    Ok(auth.tokens.access_token)
}

pub fn fetch_usage() -> Result<CodexUsage, CodexError> {
    let token = read_token()?;

    let client = reqwest::blocking::Client::builder()
        .timeout(TIMEOUT)
        .build()
        .map_err(|e| CodexError::Api(format!("http client error: {e}")))?;

    let resp = client
        .get(USAGE_URL)
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .map_err(|e| CodexError::Api(format!("request failed: {e}")))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().unwrap_or_default();
        if status.as_u16() == 401 || status.as_u16() == 403 {
            return Err(CodexError::NotConfigured(format!(
                "token expired or invalid ({status}). Run `codex login`"
            )));
        }
        return Err(CodexError::Api(format!("API error {status}: {body}")));
    }

    let usage: UsageResponse = resp
        .json()
        .map_err(|e| CodexError::Api(format!("cannot parse response: {e}")))?;

    let primary = usage
        .rate_limit
        .as_ref()
        .and_then(|rl| rl.primary_window.as_ref())
        .and_then(|w| parse_window("Session", w));

    let secondary = usage
        .rate_limit
        .as_ref()
        .and_then(|rl| rl.secondary_window.as_ref())
        .and_then(|w| parse_window("Weekly", w));

    Ok(CodexUsage {
        plan: usage.plan_type.unwrap_or_else(|| "unknown".into()),
        primary,
        secondary,
    })
}

fn parse_window(label: &str, w: &WindowSnapshot) -> Option<RateWindow> {
    let used = w.used_percent?;
    Some(RateWindow {
        label: label.into(),
        used_percent: used,
        reset_seconds: w.reset_after_seconds.unwrap_or(0.0) as u64,
        window_seconds: w.limit_window_seconds.unwrap_or(0.0) as u64,
    })
}
