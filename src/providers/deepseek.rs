//! DeepSeek prepaid API balance. DeepSeek has no usage-limit API, only a balance.

use serde::Deserialize;

use super::{api_key, parse_amount, Ctx};
use crate::http;
use crate::model::{FetchError, Meter, MeterKind, NoteLevel, Usage};

const BALANCE_URL: &str = "https://api.deepseek.com/user/balance";
const REAUTH_HINT: &str = "check DEEPSEEK_API_KEY";

#[derive(Deserialize)]
struct BalanceResponse {
    is_available: Option<bool>,
    balance_infos: Option<Vec<BalanceInfo>>,
}

#[derive(Deserialize)]
struct BalanceInfo {
    currency: String,
    total_balance: String,
    #[serde(default)]
    granted_balance: String,
    #[serde(default)]
    topped_up_balance: String,
}

pub const KEY_ENV: &str = "DEEPSEEK_API_KEY";
/// Keychain item for a key pasted into the menu-bar app.
pub const KEYCHAIN_SERVICE: &str = "aiu: DeepSeek API key";

pub fn fetch(ctx: &Ctx) -> Result<Usage, FetchError> {
    let key = api_key(KEY_ENV, KEYCHAIN_SERVICE, ctx.timeout)?;
    let client = ctx.client()?;
    let resp: BalanceResponse = http::send_json(
        client
            .get(BALANCE_URL)
            .bearer_auth(key)
            .header("Accept", "application/json"),
        REAUTH_HINT,
    )?;
    build_usage(resp)
}

fn build_usage(resp: BalanceResponse) -> Result<Usage, FetchError> {
    let mut usage = Usage::default();
    for b in resp.balance_infos.unwrap_or_default() {
        let amount = parse_amount(&b.total_balance).ok_or_else(|| {
            FetchError::Failed(format!(
                "unexpected {} balance \"{}\"",
                b.currency, b.total_balance
            ))
        })?;
        let granted = parse_amount(&b.granted_balance).unwrap_or(0.0);
        let topped_up = parse_amount(&b.topped_up_balance).unwrap_or(0.0);
        let detail =
            (granted != 0.0).then(|| format!("{topped_up:.2} topped up + {granted:.2} granted"));
        usage.meters.push(Meter {
            label: "Balance".into(),
            kind: MeterKind::Balance {
                amount,
                currency: b.currency,
                detail,
            },
        });
    }
    if usage.meters.is_empty() {
        usage.note(NoteLevel::Info, "no balance reported");
    }
    if resp.is_available == Some(false) {
        usage.note(
            NoteLevel::Warn,
            "balance exhausted — API calls will fail until you top up at platform.deepseek.com",
        );
    }
    Ok(usage)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_balance_and_flags_exhaustion() {
        let raw = r#"{"is_available": false, "balance_infos": [
            {"currency": "USD", "total_balance": "-0.01", "granted_balance": "0.00", "topped_up_balance": "-0.01"}]}"#;
        let usage = build_usage(serde_json::from_str(raw).unwrap()).unwrap();
        match &usage.meters[0].kind {
            MeterKind::Balance {
                amount,
                currency,
                detail,
            } => {
                assert_eq!(*amount, -0.01);
                assert_eq!(currency, "USD");
                assert_eq!(*detail, None);
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(usage.notes[0].level, NoteLevel::Warn);
    }

    #[test]
    fn shows_granted_split() {
        let raw = r#"{"is_available": true, "balance_infos": [
            {"currency": "CNY", "total_balance": "110.00", "granted_balance": "10.00", "topped_up_balance": "100.00"}]}"#;
        let usage = build_usage(serde_json::from_str(raw).unwrap()).unwrap();
        match &usage.meters[0].kind {
            MeterKind::Balance { detail, .. } => {
                assert_eq!(detail.as_deref(), Some("100.00 topped up + 10.00 granted"))
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(usage.notes.is_empty());
    }

    #[test]
    fn tolerates_missing_fields_and_rejects_garbage() {
        let usage =
            build_usage(serde_json::from_str(r#"{"balance_infos": null}"#).unwrap()).unwrap();
        assert!(usage.meters.is_empty());
        assert_eq!(usage.notes.len(), 1);
        assert_eq!(usage.notes[0].level, NoteLevel::Info);

        let raw = r#"{"is_available": true, "balance_infos": [{"currency": "USD", "total_balance": "n/a"}]}"#;
        assert!(build_usage(serde_json::from_str(raw).unwrap()).is_err());
    }
}
