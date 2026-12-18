//! Google Antigravity usage limits, read via `agy usage --json`.

use chrono::{DateTime, Utc};
use serde::Deserialize;

use super::{env_nonempty, title_case, Ctx};
use crate::cmd::{self, Output, RunError};
use crate::http;
use crate::model::{FetchError, Meter, Usage, DAY, HOUR, WEEK};

/// The `agy` CLI keeps its Google login in the Keychain.
pub(super) fn stores() -> Vec<super::Store> {
    vec![super::Store::keychain("gemini", Some("antigravity"))]
}

const EXTRA_ENV: [(&str, &str); 1] = [("AGY_CLI_DISABLE_AUTO_UPDATE", "true")];

#[derive(Deserialize)]
struct CliResponse {
    status: Option<String>,
    response: Option<String>,
    command: Option<CommandPayload>,
}

#[derive(Deserialize)]
struct CommandPayload {
    data: Option<UsageData>,
}

#[derive(Deserialize)]
struct UsageData {
    #[serde(default)]
    groups: Vec<QuotaGroup>,
}

#[derive(Deserialize)]
struct QuotaGroup {
    name: Option<String>,
    #[serde(default)]
    buckets: Vec<QuotaBucket>,
}

#[derive(Deserialize)]
struct QuotaBucket {
    id: Option<String>,
    name: Option<String>,
    window: Option<String>,
    remaining_fraction: Option<f64>,
    reset_time: Option<DateTime<Utc>>,
    /// Not in force right now: Antigravity switches a group's 5-hour limit off while its
    /// weekly limit is used up, leaving a stale fraction behind.
    #[serde(default)]
    disabled: bool,
    /// Anything else, to tell a renamed field from an omitted zero.
    #[serde(flatten)]
    other: serde_json::Map<String, serde_json::Value>,
}

impl QuotaBucket {
    /// Share left, if it can be told. Protobuf JSON omits a 0.0 fraction, so a missing one
    /// means "used up" — but only when the bucket otherwise looks as usual: a real reset
    /// time (a used-up quota is waiting for one) and no unknown field that looks like a
    /// renamed fraction. Anything else is a format change, not 100 %.
    fn remaining(&self) -> Option<f64> {
        if let Some(f) = self.remaining_fraction {
            return f.is_finite().then(|| f.clamp(0.0, 1.0));
        }
        let renamed = self.other.keys().any(|k| {
            let k = k.to_ascii_lowercase();
            k.contains("remaining") || k.contains("fraction")
        });
        let real_reset = self.reset_time.is_some_and(|t| t.timestamp() > 0);
        (!renamed && real_reset).then_some(0.0)
    }
}

pub fn fetch(ctx: &Ctx) -> Result<Usage, FetchError> {
    let out = run_agy(ctx.timeout)?;
    parse_cli_output(&out)
}

fn run_agy(timeout: std::time::Duration) -> Result<Output, FetchError> {
    let run = |program: &str| cmd::run_with_env(program, &["usage", "--json"], &EXTRA_ENV, timeout);
    let other = |program: &str, e: String| FetchError::Failed(format!("cannot run {program}: {e}"));
    let timed_out = || FetchError::Failed("`agy usage` timed out".into());

    if let Some(explicit) = env_nonempty("ANTIGRAVITY_CLI_PATH") {
        return run(&explicit).map_err(|e| match e {
            RunError::NotFound => FetchError::Failed(format!(
                "ANTIGRAVITY_CLI_PATH ({explicit}) could not be executed"
            )),
            RunError::TimedOut => timed_out(),
            RunError::Other(e) => other(&explicit, e),
        });
    }

    let not_installed = || FetchError::NotConfigured("`agy` is not installed".into());
    match run("agy") {
        Ok(out) => Ok(out),
        Err(RunError::TimedOut) => Err(timed_out()),
        Err(RunError::Other(e)) => Err(other("`agy`", e)),
        Err(RunError::NotFound) => {
            let local_bin = dirs::home_dir().map(|h| h.join(".local/bin/agy"));
            let Some(path) = local_bin.as_deref().and_then(|p| p.to_str()) else {
                return Err(not_installed());
            };
            run(path).map_err(|e| match e {
                RunError::NotFound => not_installed(),
                RunError::TimedOut => timed_out(),
                RunError::Other(e) => other(path, e),
            })
        }
    }
}

fn parse_cli_output(out: &Output) -> Result<Usage, FetchError> {
    let trimmed = out.stdout.trim();
    if out.success() {
        if let Ok(parsed) = serde_json::from_str::<CliResponse>(trimmed) {
            if parsed.status.as_deref() == Some("SUCCESS") {
                if let Some(data) = parsed.command.and_then(|c| c.data) {
                    return build_usage(data);
                }
            }
            if let Some(resp) = parsed.response.as_deref() {
                return Err(classify_error(resp));
            }
        }
    }

    let detail = match out.last_error_line() {
        "" => trimmed,
        line => line,
    };
    if detail.is_empty() {
        Err(FetchError::Failed(format!(
            "`agy usage` failed (exit {})",
            out.code.unwrap_or(-1)
        )))
    } else {
        Err(classify_error(detail))
    }
}

fn classify_error(msg: &str) -> FetchError {
    let lower = msg.to_ascii_lowercase();
    if lower.contains("please sign in")
        || lower.contains("not signed in")
        || lower.contains("not logged")
        || lower.contains("unauthenticated")
    {
        FetchError::NotConfigured("Antigravity CLI is not signed in".into())
    } else {
        FetchError::Failed(format!("`agy usage` failed: {}", http::excerpt(msg)))
    }
}

fn build_usage(data: UsageData) -> Result<Usage, FetchError> {
    let mut usage = Usage::default();
    let mut unreadable = 0;
    for mut group in data.groups {
        let prefix = group_prefix(group.name.as_deref().unwrap_or(""));
        group
            .buckets
            .sort_by_key(|b| window_order(b.window.as_deref(), b.id.as_deref()));

        for bucket in group.buckets.into_iter().filter(|b| !b.disabled) {
            let win = window_label(bucket.window.as_deref(), bucket.name.as_deref());
            let label = if prefix.is_empty() {
                win
            } else {
                format!("{prefix} {win}")
            };
            let Some(remaining) = bucket.remaining() else {
                unreadable += 1;
                continue;
            };
            let used_percent = (1.0 - remaining) * 100.0;
            // Unused buckets report the Unix epoch (1970-01-01T00:00:00Z) as reset_time.
            let resets_at = bucket.reset_time.filter(|dt| dt.timestamp() > 0);
            let window = window_secs(bucket.window.as_deref(), bucket.id.as_deref());
            usage
                .meters
                .push(Meter::percent(label, used_percent, None, resets_at).window(window));
        }
    }
    if unreadable > 0 {
        if usage.meters.is_empty() {
            return Err(FetchError::Failed(
                "`agy usage` answered in a format aiu doesn't know — aiu needs an update".into(),
            ));
        }
        usage.note(
            crate::model::NoteLevel::Warn,
            format!("{unreadable} limit(s) in an unknown format were left out"),
        );
    }
    Ok(usage)
}

fn group_prefix(name: &str) -> String {
    let trimmed = name.trim();
    let without_suffix = if trimmed.to_ascii_lowercase().ends_with(" models") {
        trimmed[..trimmed.len() - " models".len()].trim()
    } else {
        trimmed
    };
    without_suffix.replace(" and ", "/")
}

fn window_order(window: Option<&str>, id: Option<&str>) -> u8 {
    match window.map(str::to_ascii_lowercase).as_deref() {
        Some("5h") => 0,
        Some("weekly") => 1,
        Some("daily") => 2,
        Some("monthly") => 3,
        _ => match id {
            Some(s) if s.ends_with("-5h") => 0,
            Some(s) if s.ends_with("-weekly") => 1,
            _ => 4,
        },
    }
}

fn window_secs(window: Option<&str>, id: Option<&str>) -> Option<i64> {
    match window_order(window, id) {
        0 => Some(5 * HOUR),
        1 => Some(WEEK),
        2 => Some(DAY),
        3 => Some(30 * DAY),
        _ => None,
    }
}

fn window_label(window: Option<&str>, fallback_name: Option<&str>) -> String {
    if let Some(w) = window.map(str::trim).filter(|s| !s.is_empty()) {
        return match w.to_ascii_lowercase().as_str() {
            "5h" => "5-hour".into(),
            "weekly" => "Weekly".into(),
            "daily" => "Daily".into(),
            "monthly" => "Monthly".into(),
            other => title_case(other),
        };
    }
    if let Some(name) = fallback_name.map(str::trim).filter(|s| !s.is_empty()) {
        let cleaned = name
            .strip_suffix(" Limit Remaining")
            .or_else(|| name.strip_suffix(" Remaining"))
            .unwrap_or(name)
            .trim();
        if !cleaned.is_empty() {
            return cleaned.to_string();
        }
    }
    "Limit".into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::MeterKind;

    const SAMPLE_JSON: &str = r#"{
        "conversation_id": "",
        "status": "SUCCESS",
        "response": "Gemini Models\tWeekly Limit Remaining\t90%\t2026-12-14T13:41:33Z\n",
        "duration_seconds": 0,
        "num_turns": 0,
        "command": {
            "name": "usage",
            "data": {
                "groups": [
                    {
                        "name": "Gemini Models",
                        "buckets": [
                            {
                                "id": "gemini-weekly",
                                "name": "Weekly Limit Remaining",
                                "window": "weekly",
                                "remaining_fraction": 0.9,
                                "reset_time": "2026-12-14T13:41:33Z"
                            },
                            {
                                "id": "gemini-5h",
                                "name": "Five Hour Limit Remaining",
                                "window": "5h",
                                "remaining_fraction": 0.65,
                                "reset_time": "2026-12-07T18:41:33Z"
                            }
                        ]
                    },
                    {
                        "name": "Claude and GPT models",
                        "buckets": [
                            {
                                "id": "3p-weekly",
                                "name": "Weekly Limit Remaining",
                                "window": "weekly",
                                "remaining_fraction": 1,
                                "reset_time": "1970-01-01T00:00:00Z"
                            },
                            {
                                "id": "3p-5h",
                                "name": "Five Hour Limit Remaining",
                                "window": "5h",
                                "reset_time": "2026-12-07T19:00:00Z"
                            }
                        ]
                    }
                ]
            }
        }
    }"#;

    #[test]
    fn parses_live_json_sorts_windows_and_ignores_epoch_resets() {
        let out = Output {
            code: Some(0),
            stdout: SAMPLE_JSON.into(),
            stderr: String::new(),
        };
        let usage = parse_cli_output(&out).unwrap();
        let labels: Vec<_> = usage.meters.iter().map(|m| m.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Gemini 5-hour",
                "Gemini Weekly",
                "Claude/GPT 5-hour",
                "Claude/GPT Weekly"
            ]
        );

        match &usage.meters[0].kind {
            MeterKind::Percent {
                used_percent,
                resets_at,
                ..
            } => {
                assert!((used_percent - 35.0).abs() < 1e-9);
                assert_eq!(resets_at.unwrap().to_rfc3339(), "2026-12-07T18:41:33+00:00");
            }
            other => panic!("unexpected {other:?}"),
        }

        // Omitted remaining_fraction (proto3 zero) maps to 100% used.
        match &usage.meters[2].kind {
            MeterKind::Percent {
                used_percent,
                resets_at,
                ..
            } => {
                assert_eq!(*used_percent, 100.0);
                assert!(resets_at.is_some());
            }
            other => panic!("unexpected {other:?}"),
        }

        // Epoch reset_time on unused bucket is cleared so renderer does not say "resetting now".
        match &usage.meters[3].kind {
            MeterKind::Percent {
                used_percent,
                resets_at,
                ..
            } => {
                assert_eq!(*used_percent, 0.0);
                assert!(resets_at.is_none());
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn classifies_unauthenticated_and_failed_cli_output() {
        let unauth = Output {
            code: Some(0),
            stdout: "Error: Please sign in to view account usage. Launch the CLI without arguments to sign in.\n".into(),
            stderr: String::new(),
        };
        assert!(matches!(
            parse_cli_output(&unauth),
            Err(FetchError::NotConfigured(_))
        ));

        let failed = Output {
            code: Some(1),
            stdout: String::new(),
            stderr: "network unreachable\n".into(),
        };
        match parse_cli_output(&failed) {
            Err(FetchError::Failed(msg)) => assert!(msg.contains("network unreachable"), "{msg}"),
            other => panic!("unexpected {other:?}"),
        }

        let huge = Output {
            code: Some(1),
            stdout: "x".repeat(10_000),
            stderr: String::new(),
        };
        match parse_cli_output(&huge) {
            Err(FetchError::Failed(msg)) => assert!(msg.chars().count() < 200, "{msg}"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn a_renamed_fraction_is_an_error_not_100_percent() {
        let renamed: UsageData = serde_json::from_str(
            r#"{"groups":[{"name":"Gemini Models","buckets":[
                {"id":"gemini-5h","window":"5h","remainingShare":0.7,"reset_time":"2026-12-14T13:41:33Z"}
            ]}]}"#,
        )
        .unwrap();
        assert!(matches!(build_usage(renamed), Err(FetchError::Failed(_))));

        // No fraction and no reset: nothing to tell it by.
        let bare: UsageData = serde_json::from_str(
            r#"{"groups":[{"name":"Gemini Models","buckets":[{"id":"gemini-5h","window":"5h"},
                {"id":"gemini-weekly","window":"weekly","remaining_fraction":0.5}]}]}"#,
        )
        .unwrap();
        let u = build_usage(bare).unwrap();
        assert_eq!(u.meters.len(), 1);
        assert_eq!(u.notes.len(), 1);
    }

    #[test]
    fn disabled_buckets_are_left_out() {
        // As `agy usage --json` reports it once the Gemini weekly limit is used up.
        let data: UsageData = serde_json::from_str(
            r#"{"groups":[{"name":"Gemini Models","buckets":[
                {"id":"gemini-weekly","window":"weekly","remaining_fraction":0,"reset_time":"2026-12-14T13:41:33Z"},
                {"id":"gemini-5h","window":"5h","disabled":true,"remaining_fraction":0.97}
            ]}]}"#,
        )
        .unwrap();
        let labels: Vec<_> = build_usage(data)
            .unwrap()
            .meters
            .into_iter()
            .map(|m| m.label)
            .collect();
        assert_eq!(labels, ["Gemini Weekly"]);
    }
}
