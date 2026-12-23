//! OpenCode Go limits. Preferably from the official usage API, with the Go key that
//! `opencode auth login` saved (or `OPENCODE_GO_API_KEY`); otherwise scraped from the
//! workspace dashboard with an `auth` cookie the user sets in `OPENCODE_GO_AUTH_COOKIE`.

use std::sync::OnceLock;

use regex::Regex;

use super::{env_nonempty, in_seconds, Ctx};
use crate::http;
use crate::model::{FetchError, Meter, Usage, DAY, HOUR, WEEK};

const WORKSPACE_ENV: &str = "OPENCODE_GO_WORKSPACE_ID";
const COOKIE_ENV: &str = "OPENCODE_GO_AUTH_COOKIE";
const REAUTH_HINT: &str =
    "the opencode.ai auth cookie expired — copy a fresh one from your browser";
// The dashboard serves a stripped-down page to non-browser user agents.
const BROWSER_UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36";

const WINDOWS: [(&str, &str, i64); 3] = [
    ("rollingUsage", "5-hour", 5 * HOUR),
    ("weeklyUsage", "Weekly", WEEK),
    ("monthlyUsage", "Monthly", 30 * DAY),
];

const KEY_ENV: &str = "OPENCODE_GO_API_KEY";
/// The documented endpoint first; the second is the one OpenCode's own console used before.
const USAGE_URLS: [&str; 2] = [
    "https://opencode.ai/inference/go/v1/usage",
    "https://opencode.ai/zen/go/v1/usage",
];

pub fn fetch(ctx: &Ctx) -> Result<Usage, FetchError> {
    match api_key() {
        Ok(Some(key)) => fetch_api(ctx, &key),
        Ok(None) => fetch_dashboard(ctx),
        // An unreadable key file only matters if the dashboard isn't set up instead.
        Err(problem) => match fetch_dashboard(ctx) {
            Err(FetchError::NotConfigured(_)) => Err(FetchError::Failed(problem)),
            other => other,
        },
    }
}

fn auth_path() -> Option<std::path::PathBuf> {
    let dir = env_nonempty("XDG_DATA_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".local/share")))?;
    Some(dir.join("opencode/auth.json"))
}

/// The key's file. A dashboard login (browser cookie) can't be told apart this way.
pub(super) fn stores() -> Vec<super::Store> {
    auth_path().map(super::Store::File).into_iter().collect()
}

/// `OPENCODE_GO_API_KEY`, else the "opencode-go" key in OpenCode's `auth.json`
/// (`$XDG_DATA_HOME/opencode` or `~/.local/share/opencode`). `Err` (a message for the user)
/// if that file exists but can't be read.
fn api_key() -> Result<Option<String>, String> {
    if let Some(k) = env_nonempty(KEY_ENV) {
        return Ok(Some(k));
    }
    let Some(path) = auth_path() else {
        return Ok(None);
    };
    let Some(raw) = super::read_if_exists(&path)? else {
        return Ok(None);
    };
    let v: serde_json::Value = serde_json::from_str(&raw)
        .map_err(|e| format!("cannot parse {}: {}", path.display(), http::json_error(&e)))?;
    Ok(v["opencode-go"]["key"]
        .as_str()
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .map(String::from))
}

#[derive(serde::Deserialize)]
struct ApiResponse {
    usage: ApiUsage,
}

#[derive(serde::Deserialize)]
struct ApiUsage {
    rolling: Option<ApiWindow>,
    weekly: Option<ApiWindow>,
    monthly: Option<ApiWindow>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiWindow {
    status: Option<String>,
    percent: Option<f64>,
    resets_at: Option<chrono::DateTime<chrono::Utc>>,
}

fn fetch_api(ctx: &Ctx, key: &str) -> Result<Usage, FetchError> {
    const HINT: &str = "the OpenCode Go key was rejected — run `opencode auth login` again";
    let mut last = None;
    for url in USAGE_URLS {
        let sent = http::send_mapped(
            ctx.client()?
                .get(url)
                .bearer_auth(key)
                .header("Accept", "application/json"),
            HINT,
            |code| match code {
                403 => Some("no OpenCode Go subscription on this key".into()),
                _ => None,
            },
        );
        match sent {
            Ok(resp) => return parse_api(http::read_json(resp)?),
            // Moved: try the other address.
            Err(FetchError::Failed(m)) if m.starts_with("HTTP 404") => last = Some(m),
            Err(e) => return Err(e),
        }
    }
    Err(FetchError::Failed(last.unwrap_or_default()))
}

fn parse_api(resp: ApiResponse) -> Result<Usage, FetchError> {
    let mut usage = Usage {
        plan: Some("Go".into()),
        ..Usage::default()
    };
    let windows = [
        (resp.usage.rolling, "5-hour", 5 * HOUR),
        (resp.usage.weekly, "Weekly", WEEK),
        (resp.usage.monthly, "Monthly", 30 * DAY),
    ];
    for (w, label, secs) in windows {
        let Some(w) = w else { continue };
        let limited = w.status.as_deref() == Some("rate-limited");
        let Some(pct) = w.percent.or(limited.then_some(100.0)) else {
            continue;
        };
        let pct = if limited { pct.max(100.0) } else { pct };
        usage.meters.push(
            Meter::percent(label, pct.clamp(0.0, 100.0), None, w.resets_at).window(Some(secs)),
        );
    }
    if usage.meters.is_empty() {
        return Err(FetchError::Failed(
            "the usage API returned no limits".into(),
        ));
    }
    Ok(usage)
}

fn fetch_dashboard(ctx: &Ctx) -> Result<Usage, FetchError> {
    let (workspace, cookie) = match (env_nonempty(WORKSPACE_ENV), env_nonempty(COOKIE_ENV)) {
        (Some(w), Some(c)) => (w, c),
        (None, None) => {
            return Err(FetchError::NotConfigured(
                "no OpenCode Go key (run `opencode auth login`) and no OPENCODE_GO_* variables"
                    .into(),
            ))
        }
        (None, Some(_)) => return Err(FetchError::Failed(format!("{WORKSPACE_ENV} is not set"))),
        (Some(_), None) => return Err(FetchError::Failed(format!("{COOKIE_ENV} is not set"))),
    };
    if !workspace
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(FetchError::Failed(format!(
            "{WORKSPACE_ENV} looks wrong (expected an id like wrk_…)"
        )));
    }
    let cookie = cookie.strip_prefix("auth=").unwrap_or(&cookie).to_string();

    let resp = http::send(
        ctx.client()?
            .get(format!("https://opencode.ai/workspace/{workspace}/go"))
            .header("Cookie", format!("auth={cookie}"))
            .header("User-Agent", BROWSER_UA)
            .header("Accept", "text/html"),
        REAUTH_HINT,
    )?;
    // An invalid cookie redirects to the sign-in flow instead of returning 401.
    let path = resp.url().path().to_string();
    if !path.starts_with("/workspace/") {
        return Err(FetchError::Failed(REAUTH_HINT.into()));
    }
    let html = http::read_text(resp)?;
    parse_dashboard(&html)
}

enum Window {
    Ok {
        pct: f64,
        reset: f64,
    },
    /// The window reported a non-"ok" status.
    Status(String),
    /// The field exists but no longer has the expected shape.
    Malformed,
    Absent,
}

fn parse_dashboard(html: &str) -> Result<Usage, FetchError> {
    let mut usage = Usage::default();
    let mut malformed = false;
    let mut status = None;
    for (field, label, secs) in WINDOWS {
        match parse_window(html, field) {
            Window::Ok { pct, reset } => {
                usage
                    .meters
                    .push(Meter::percent(label, pct, None, in_seconds(reset)).window(Some(secs)));
            }
            Window::Status(s) => status = Some(s),
            Window::Malformed => malformed = true,
            Window::Absent => {}
        }
    }

    if usage.meters.is_empty() {
        let msg = match (status, malformed) {
            (Some(s), _) => format!("dashboard reports status \"{s}\" for usage"),
            (None, true) => "dashboard format changed — the parser needs updating".into(),
            (None, false) => {
                "no usage data on the dashboard (is OpenCode Go active for this workspace?)".into()
            }
        };
        return Err(FetchError::Failed(msg));
    }
    Ok(usage)
}

/// Parses a serialized object such as
/// `rollingUsage:$R[3]={status:"ok",resetInSec:1234,usagePercent:20}`.
fn parse_window(html: &str, field: &str) -> Window {
    static PAIR: OnceLock<Regex> = OnceLock::new();
    let Some(object) = Regex::new(&format!(
        r"{}:(?:\$R\[\d+\]=)?\{{([^}}]*)\}}",
        regex::escape(field)
    ))
    .ok()
    .and_then(|re| re.captures(html))
    .and_then(|c| c.get(1))
    .map(|m| m.as_str()) else {
        return Window::Absent;
    };

    let re = PAIR.get_or_init(|| {
        Regex::new(r#"(\w+):(?:(-?\d+(?:\.\d+)?)|"([^"]*)")"#).expect("valid regex")
    });
    let (mut pct, mut reset, mut status) = (None, None, None);
    for caps in re.captures_iter(object) {
        let number = caps.get(2).and_then(|m| m.as_str().parse::<f64>().ok());
        match &caps[1] {
            "usagePercent" => pct = number,
            "resetInSec" => reset = number,
            "status" => status = caps.get(3).map(|m| m.as_str().to_string()),
            _ => {}
        }
    }
    match (status, pct, reset) {
        (Some(s), _, _) if s != "ok" => Window::Status(s),
        (_, Some(pct), Some(reset)) => Window::Ok { pct, reset },
        _ => Window::Malformed,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_the_documented_usage_response() {
        // From https://opencode.ai/docs/go (Usage).
        let raw = r#"{"usage":{"rolling":{"status":"ok","percent":30,"resetsAt":"2026-11-21T15:00:00.000Z"},"weekly":{"status":"rate-limited","percent":100,"resetsAt":"2026-11-23T00:00:00.000Z"},"monthly":{"status":"ok","percent":50,"resetsAt":"2026-12-01T00:00:00.000Z"}}}"#;
        let u = parse_api(serde_json::from_str(raw).unwrap()).unwrap();
        let got: Vec<_> = u
            .meters
            .iter()
            .map(|m| match &m.kind {
                crate::model::MeterKind::Percent {
                    used_percent,
                    resets_at,
                    window_secs,
                    ..
                } => (
                    m.label.as_str(),
                    *used_percent,
                    resets_at.is_some(),
                    *window_secs,
                ),
                _ => panic!(),
            })
            .collect();
        assert_eq!(
            got,
            [
                ("5-hour", 30.0, true, Some(5 * HOUR)),
                ("Weekly", 100.0, true, Some(WEEK)),
                ("Monthly", 50.0, true, Some(30 * DAY)),
            ]
        );
    }

    use super::*;
    use crate::model::MeterKind;

    #[test]
    fn parses_all_windows_in_any_field_order() {
        let html = r#"<script>$R[1]={rollingUsage:$R[2]={status:"ok",resetInSec:13320,usagePercent:20},
            weeklyUsage:$R[3]={usagePercent:40.5,resetInSec:237600},
            monthlyUsage:$R[4]={resetInSec:2584800,usagePercent:15}}</script>"#;
        let usage = parse_dashboard(html).unwrap();
        let labels: Vec<_> = usage.meters.iter().map(|m| m.label.as_str()).collect();
        assert_eq!(labels, ["5-hour", "Weekly", "Monthly"]);
        match &usage.meters[1].kind {
            MeterKind::Percent { used_percent, .. } => assert_eq!(*used_percent, 40.5),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn skips_windows_with_error_status() {
        let html = r#"rollingUsage:$R[2]={status:"error",resetInSec:0,usagePercent:0},
            weeklyUsage:$R[3]={status:"ok",usagePercent:10,resetInSec:60}"#;
        let usage = parse_dashboard(html).unwrap();
        let labels: Vec<_> = usage.meters.iter().map(|m| m.label.as_str()).collect();
        assert_eq!(labels, ["Weekly"]);

        let only_error =
            r#"rollingUsage:$R[2]={status:"rate_limited",usagePercent:0,resetInSec:0}"#;
        match parse_dashboard(only_error) {
            Err(FetchError::Failed(msg)) => assert!(msg.contains("rate_limited"), "{msg}"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn reports_format_change() {
        let html = r#"rollingUsage:$R[2]={percent:"20%"}"#;
        match parse_dashboard(html) {
            Err(FetchError::Failed(msg)) => assert!(msg.contains("format changed")),
            other => panic!("unexpected {other:?}"),
        }
    }
}
