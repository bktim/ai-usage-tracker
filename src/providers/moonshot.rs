//! Moonshot AI (Kimi) prepaid API balance, from the documented balance endpoint
//! (platform.kimi.ai/docs/api/balance). Moonshot has no usage-limit API, only a balance.

use serde::Deserialize;

use super::{api_key, Ctx};
use crate::http;
use crate::model::{FetchError, Meter, MeterKind, NoteLevel, Usage};

const BALANCE_URL: &str = "https://api.moonshot.ai/v1/users/me/balance";
/// The international platform bills in US dollars; its docs give every amount in USD.
const CURRENCY: &str = "USD";
const REAUTH_HINT: &str =
    "check MOONSHOT_API_KEY (keys from platform.moonshot.cn or platform.kimi.com don't work here)";

#[derive(Deserialize)]
struct BalanceResponse {
    code: Option<i64>,
    status: Option<bool>,
    data: Option<BalanceData>,
}

#[derive(Deserialize)]
struct BalanceData {
    available_balance: f64,
    #[serde(default)]
    voucher_balance: f64,
    #[serde(default)]
    cash_balance: f64,
}

pub const KEY_ENV: &str = "MOONSHOT_API_KEY";
/// Keychain item for a key pasted into the menu-bar app.
pub const KEYCHAIN_SERVICE: &str = "aiu: Moonshot API key";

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
    if resp.status == Some(false) || resp.code.is_some_and(|c| c != 0) {
        return Err(FetchError::Failed(format!(
            "Moonshot reported an error (code {})",
            resp.code
                .map_or_else(|| "unknown".into(), |c| c.to_string())
        )));
    }
    let Some(data) = resp.data else {
        let mut usage = Usage::default();
        usage.note(NoteLevel::Info, "no balance reported");
        return Ok(usage);
    };
    let mut usage = Usage::default();
    // Vouchers are granted credit; cash goes negative when the account owes money.
    let detail = (data.voucher_balance != 0.0).then(|| {
        format!(
            "{:.2} cash + {:.2} voucher",
            data.cash_balance, data.voucher_balance
        )
    });
    usage.meters.push(Meter {
        label: "Balance".into(),
        kind: MeterKind::Balance {
            amount: data.available_balance,
            currency: CURRENCY.into(),
            detail,
        },
    });
    if data.available_balance <= 0.0 {
        usage.note(
            NoteLevel::Warn,
            "balance exhausted — API calls will fail until you top up at platform.kimi.ai",
        );
    }
    Ok(usage)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn balance(usage: &Usage) -> (f64, &str, Option<&str>) {
        match &usage.meters[0].kind {
            MeterKind::Balance {
                amount,
                currency,
                detail,
            } => (*amount, currency.as_str(), detail.as_deref()),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn parses_documented_response() {
        let raw = r#"{"code": 0, "data": {"available_balance": 49.58894,
            "voucher_balance": 46.58893, "cash_balance": 3.00001}, "scode": "0x0", "status": true}"#;
        let usage = build_usage(serde_json::from_str(raw).unwrap()).unwrap();
        assert_eq!(
            balance(&usage),
            (49.58894, "USD", Some("3.00 cash + 46.59 voucher"))
        );
        assert!(usage.notes.is_empty());
    }

    #[test]
    fn cash_only_has_no_detail() {
        let raw = r#"{"code": 0, "data": {"available_balance": 12.5,
            "voucher_balance": 0, "cash_balance": 12.5}, "status": true}"#;
        let usage = build_usage(serde_json::from_str(raw).unwrap()).unwrap();
        assert_eq!(balance(&usage), (12.5, "USD", None));
    }

    #[test]
    fn flags_exhaustion_and_debt() {
        let raw = r#"{"code": 0, "data": {"available_balance": 0,
            "voucher_balance": 0, "cash_balance": -1.25}, "status": true}"#;
        let usage = build_usage(serde_json::from_str(raw).unwrap()).unwrap();
        assert_eq!(balance(&usage).0, 0.0);
        assert_eq!(usage.notes.len(), 1);
        assert_eq!(usage.notes[0].level, NoteLevel::Warn);
    }

    #[test]
    fn missing_data_is_a_note_and_errors_fail() {
        let usage =
            build_usage(serde_json::from_str(r#"{"code": 0, "status": true}"#).unwrap()).unwrap();
        assert!(usage.meters.is_empty());
        assert_eq!(usage.notes[0].level, NoteLevel::Info);

        let err = build_usage(serde_json::from_str(r#"{"code": 5, "status": false}"#).unwrap());
        assert!(matches!(err, Err(FetchError::Failed(m)) if m.contains("code 5")));

        let garbage = r#"{"code": 0, "data": {"available_balance": "n/a"}}"#;
        assert!(serde_json::from_str::<BalanceResponse>(garbage).is_err());
    }
}
