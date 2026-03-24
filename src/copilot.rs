use std::env;
use std::process::Command;
use std::time::Duration;

use serde::Deserialize;

const COPILOT_INTERNAL_URL: &str = "https://api.github.com/copilot_internal/user";
const TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug)]
pub enum CopilotError {
    NotConfigured(String),
    Api(String),
}

#[derive(Debug)]
pub struct CopilotUsage {
    pub plan: String,
    pub quotas: Vec<QuotaSnapshot>,
    pub reset_date: Option<String>,
}

#[derive(Debug)]
pub struct QuotaSnapshot {
    pub name: String,
    pub entitlement: u64,
    pub remaining: u64,
    pub unlimited: bool,
}

#[derive(Deserialize)]
struct InternalUserResponse {
    #[serde(default)]
    copilot_plan: Option<String>,
    #[serde(default)]
    quota_reset_date: Option<String>,
    #[serde(default)]
    quota_snapshots: Option<serde_json::Value>,
}

fn get_github_token() -> Result<String, CopilotError> {
    if let Ok(token) = env::var("GITHUB_TOKEN") {
        if !token.is_empty() {
            return Ok(token);
        }
    }

    if let Ok(token) = env::var("GH_TOKEN") {
        if !token.is_empty() {
            return Ok(token);
        }
    }

    let output = Command::new("gh")
        .args(["auth", "token"])
        .output()
        .map_err(|_| {
            CopilotError::NotConfigured(
                "`gh` CLI not found. Install it or set GITHUB_TOKEN".into(),
            )
        })?;

    if !output.status.success() {
        return Err(CopilotError::NotConfigured(
            "`gh auth token` failed. Run `gh auth login`".into(),
        ));
    }

    let token = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if token.is_empty() {
        return Err(CopilotError::NotConfigured(
            "empty token from `gh auth token`. Run `gh auth login`".into(),
        ));
    }

    Ok(token)
}

pub fn fetch_usage() -> Result<CopilotUsage, CopilotError> {
    let token = get_github_token()?;

    let client = reqwest::blocking::Client::builder()
        .timeout(TIMEOUT)
        .build()
        .map_err(|e| CopilotError::Api(format!("http client error: {e}")))?;

    let resp = client
        .get(COPILOT_INTERNAL_URL)
        .header("Authorization", format!("Bearer {token}"))
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", "ai-usage-cli")
        .send()
        .map_err(|e| CopilotError::Api(format!("request failed: {e}")))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().unwrap_or_default();
        if status.as_u16() == 401 {
            return Err(CopilotError::NotConfigured(
                "GitHub token is invalid or expired. Run `gh auth login`".into(),
            ));
        }
        if status.as_u16() == 404 {
            return Err(CopilotError::Api(
                "Copilot not active on this account".into(),
            ));
        }
        return Err(CopilotError::Api(format!("API error {status}: {body}")));
    }

    let data: InternalUserResponse = resp
        .json()
        .map_err(|e| CopilotError::Api(format!("cannot parse response: {e}")))?;

    let quotas = parse_quota_snapshots(&data.quota_snapshots);

    Ok(CopilotUsage {
        plan: data.copilot_plan.unwrap_or_else(|| "unknown".into()),
        quotas,
        reset_date: data.quota_reset_date,
    })
}

fn parse_quota_snapshots(snapshots: &Option<serde_json::Value>) -> Vec<QuotaSnapshot> {
    let Some(serde_json::Value::Object(map)) = snapshots else {
        return Vec::new();
    };

    let mut quotas = Vec::new();

    for (key, value) in map {
        let Some(obj) = value.as_object() else {
            continue;
        };

        let unlimited = obj
            .get("unlimited")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let entitlement = obj
            .get("entitlement")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);

        let remaining = obj
            .get("remaining")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);

        let name = match key.as_str() {
            "premium_interactions" => "Premium Reqs".into(),
            "chat" => "Chat".into(),
            "completions" => "Completions".into(),
            other => other.replace('_', " "),
        };

        quotas.push(QuotaSnapshot {
            name,
            entitlement,
            remaining,
            unlimited,
        });
    }

    quotas
}
