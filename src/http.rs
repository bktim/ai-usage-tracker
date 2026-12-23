use std::io::Read;
use std::time::Duration;

use reqwest::blocking::{Client, RequestBuilder, Response};
use serde::de::DeserializeOwned;

use crate::model::FetchError;

/// Prefix of every 401/403 error message, so callers can recognise rejected credentials.
pub const AUTH_REJECTED: &str = "authentication rejected";
/// Prefix of every 429 error message, so the menu-bar app can back off.
pub const RATE_LIMITED: &str = "rate limited by the provider";

/// Whether a provider's error says its login is no good (rejected, expired, revoked):
/// asking again with the same login is pointless until it changes. (Used by the menu-bar
/// app, which refreshes on its own.)
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn is_login_failure(msg: &str) -> bool {
    msg.starts_with(AUTH_REJECTED)
        || msg.contains("login has expired")
        || msg.contains("login was revoked")
}

/// Largest response body read into memory. Usage responses are a few KiB; the OpenCode
/// dashboard page is the biggest at a few hundred.
const MAX_BODY: u64 = 8 * 1024 * 1024;

pub const USER_AGENT: &str = concat!("aiu/", env!("CARGO_PKG_VERSION"));

/// `Err` (a message for the user) if TLS can't be set up, e.g. when the system's root
/// certificates are damaged.
pub fn client(timeout: Duration) -> Result<Client, String> {
    Client::builder()
        .timeout(timeout)
        .connect_timeout(timeout.min(Duration::from_secs(5)))
        .user_agent(USER_AGENT)
        // Every endpoint is HTTPS; never follow a redirect down to plain HTTP.
        .https_only(true)
        .build()
        .map_err(|e| {
            let why =
                std::error::Error::source(&e).map_or_else(|| e.to_string(), |s| s.to_string());
            format!(
                "cannot set up secure connections ({why}) — check this system's CA certificates"
            )
        })
}

/// Sends `req` and returns the response if it has a success status.
/// `auth_hint` is appended to 401/403 errors to tell the user how to re-authenticate.
pub fn send(req: RequestBuilder, auth_hint: &str) -> Result<Response, FetchError> {
    send_mapped(req, auth_hint, |_| None)
}

/// Like [`send`], but `on_status` may supply a provider-specific message for an error status.
pub fn send_mapped(
    req: RequestBuilder,
    auth_hint: &str,
    on_status: impl Fn(u16) -> Option<String>,
) -> Result<Response, FetchError> {
    let resp = req.send().map_err(describe_transport_error)?;
    let status = resp.status();
    if status.is_success() {
        return Ok(resp);
    }

    let code = status.as_u16();
    if let Some(msg) = on_status(code) {
        return Err(FetchError::Failed(msg));
    }
    let retry_after = resp
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok());
    let body = read_text(resp).unwrap_or_default();
    let msg = match code {
        401 | 403 => format!("{AUTH_REJECTED} (HTTP {code}) — {auth_hint}"),
        429 => match retry_after {
            Some(secs) if secs >= 60 => format!(
                "{RATE_LIMITED} (HTTP 429) — try again in {}",
                crate::render::format_duration(secs)
            ),
            _ => format!("{RATE_LIMITED} (HTTP 429) — try again in a few minutes"),
        },
        _ => match snippet(&body) {
            Some(s) => format!("HTTP {code}: {s}"),
            None => format!("HTTP {code}"),
        },
    };
    Err(FetchError::Failed(msg))
}

pub fn send_json<T: DeserializeOwned>(
    req: RequestBuilder,
    auth_hint: &str,
) -> Result<T, FetchError> {
    read_json(send(req, auth_hint)?)
}

/// Reads a successful response as JSON. Transport errors mid-body are reported as such,
/// not as a format problem.
pub fn read_json<T: DeserializeOwned>(resp: Response) -> Result<T, FetchError> {
    let text = read_text(resp)?;
    serde_json::from_str(&text)
        .map_err(|e| FetchError::Failed(format!("unexpected response format: {}", json_error(&e))))
}

/// A JSON error fit to show, log and cache: serde's own message can quote the offending
/// value (`invalid type: string "…"`), which in a credentials file may be a secret. Only
/// "missing field `name`" is kept as is — the name comes from our own structs.
pub fn json_error(e: &serde_json::Error) -> String {
    use serde_json::error::Category;
    let msg = e.to_string();
    let what = if msg.starts_with("missing field `") {
        msg.split(" at line ").next().unwrap_or(&msg).to_string()
    } else {
        match e.classify() {
            Category::Syntax => "not valid JSON".into(),
            Category::Eof => "cut off".into(),
            Category::Data => "unexpected structure".into(),
            Category::Io => "read error".into(),
        }
    };
    format!("{what} (line {}, column {})", e.line(), e.column())
}

/// Reads a response body as text, refusing bodies over [`MAX_BODY`].
pub fn read_text(resp: Response) -> Result<String, FetchError> {
    let mut buf = Vec::new();
    resp.take(MAX_BODY + 1).read_to_end(&mut buf).map_err(|e| {
        match e.into_inner().map(|e| e.downcast::<reqwest::Error>()) {
            Some(Ok(e)) => describe_transport_error(*e),
            _ => FetchError::Failed("connection lost while reading the response".into()),
        }
    })?;
    if buf.len() as u64 > MAX_BODY {
        return Err(FetchError::Failed(format!(
            "response larger than {} MiB — refusing to read it",
            MAX_BODY / 1024 / 1024
        )));
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

pub fn describe_transport_error(e: reqwest::Error) -> FetchError {
    let msg = if e.is_timeout() {
        "request timed out".to_string()
    } else if e.is_connect() {
        "could not connect (offline?)".to_string()
    } else {
        // Strip the URL: it may carry identifiers and only adds noise.
        format!("request failed: {}", e.without_url())
    };
    FetchError::Failed(msg)
}

/// A short single-line excerpt of an error body, skipping HTML pages.
fn snippet(body: &str) -> Option<String> {
    let trimmed = body.trim();
    if trimmed.is_empty() || trimmed.starts_with('<') {
        return None;
    }
    Some(excerpt(trimmed))
}

/// `text` on one line, cut to 160 characters: fit for an error message.
pub fn excerpt(text: &str) -> String {
    const MAX: usize = 160;
    let one_line: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() > MAX {
        format!("{}…", one_line.chars().take(MAX).collect::<String>())
    } else {
        one_line
    }
}

#[cfg(test)]
mod tests {
    use super::{json_error, snippet};

    #[test]
    fn json_errors_never_quote_values() {
        #[derive(Debug, serde::Deserialize)]
        #[allow(dead_code)]
        struct Login {
            key: String,
        }
        let e = serde_json::from_str::<std::collections::HashMap<String, Login>>(
            r#"{"a": "secret-token-value"}"#,
        )
        .unwrap_err();
        assert!(e.to_string().contains("secret-token-value"), "premise");
        let shown = json_error(&e);
        assert!(!shown.contains("secret"), "{shown}");
        assert!(shown.starts_with("unexpected structure (line 1"), "{shown}");

        let e = serde_json::from_str::<Login>("{}").unwrap_err();
        assert_eq!(json_error(&e), "missing field `key` (line 1, column 2)");
    }

    #[test]
    fn snippet_skips_html_and_truncates() {
        assert_eq!(snippet("<!doctype html><html>…"), None);
        assert_eq!(snippet("  \n "), None);
        assert_eq!(
            snippet("{\"error\":\n  \"bad\"}").as_deref(),
            Some("{\"error\": \"bad\"}")
        );
        let long = "x".repeat(500);
        assert_eq!(snippet(&long).unwrap().chars().count(), 161);
    }
}
