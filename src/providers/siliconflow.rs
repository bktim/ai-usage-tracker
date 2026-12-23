//! SiliconFlow prepaid API balance, from the documented user-info endpoint
//! (docs.siliconflow.com/en/api-reference/userinfo/get-user-info). SiliconFlow has no
//! usage-limit API, only a balance.

use serde::Deserialize;

use super::{api_key, parse_amount, Ctx};
use crate::http;
use crate::model::{FetchError, Meter, MeterKind, NoteLevel, Usage};

const USER_INFO_URL: &str = "https://api.siliconflow.com/v1/user/info";
/// The international platform (siliconflow.com) bills in US dollars.
const CURRENCY: &str = "USD";
/// The documented success code.
const OK_CODE: i64 = 20000;
const REAUTH_HINT: &str =
    "check SILICONFLOW_API_KEY (keys from the China platform, siliconflow.cn, don't work here)";

#[derive(Deserialize)]
struct UserInfoResponse {
    code: Option<i64>,
    status: Option<bool>,
    data: Option<UserData>,
}

/// Only the balance fields; the endpoint also returns account details (id, name, email),
/// which aiu deliberately does not read.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UserData {
    total_balance: String,
    /// Granted (gift) credit.
    #[serde(default)]
    balance: String,
    /// Topped-up credit.
    #[serde(default)]
    charge_balance: String,
}

pub const KEY_ENV: &str = "SILICONFLOW_API_KEY";
/// Keychain item for a key pasted into the menu-bar app.
pub const KEYCHAIN_SERVICE: &str = "aiu: SiliconFlow API key";

pub fn fetch(ctx: &Ctx) -> Result<Usage, FetchError> {
    let key = api_key(KEY_ENV, KEYCHAIN_SERVICE, ctx.timeout)?;
    let client = ctx.client()?;
    let resp: UserInfoResponse = http::send_json(
        client
            .get(USER_INFO_URL)
            .bearer_auth(key)
            .header("Accept", "application/json"),
        REAUTH_HINT,
    )?;
    build_usage(resp)
}

fn build_usage(resp: UserInfoResponse) -> Result<Usage, FetchError> {
    if resp.status == Some(false) || resp.code.is_some_and(|c| c != OK_CODE) {
        return Err(FetchError::Failed(format!(
            "SiliconFlow reported an error (code {})",
            resp.code
                .map_or_else(|| "unknown".into(), |c| c.to_string())
        )));
    }
    let mut usage = Usage::default();
    let Some(data) = resp.data else {
        usage.note(NoteLevel::Info, "no balance reported");
        return Ok(usage);
    };
    let amount = parse_amount(&data.total_balance).ok_or_else(|| {
        FetchError::Failed(format!("unexpected balance \"{}\"", data.total_balance))
    })?;
    let granted = parse_amount(&data.balance).unwrap_or(0.0);
    let topped_up = parse_amount(&data.charge_balance).unwrap_or(0.0);
    let detail =
        (granted != 0.0).then(|| format!("{topped_up:.2} topped up + {granted:.2} granted"));
    usage.meters.push(Meter {
        label: "Balance".into(),
        kind: MeterKind::Balance {
            amount,
            currency: CURRENCY.into(),
            detail,
        },
    });
    if amount <= 0.0 {
        usage.note(
            NoteLevel::Warn,
            "balance exhausted — API calls will fail until you top up at cloud.siliconflow.com",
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
        // The documented example, with placeholder account fields.
        let raw = r#"{"code": 20000, "message": "OK", "status": true, "data": {
            "id": "userid", "name": "", "image": "", "email": "", "isAdmin": false,
            "balance": "0.88", "status": "normal", "introduction": "", "role": "",
            "chargeBalance": "88.00", "totalBalance": "88.88"}}"#;
        let usage = build_usage(serde_json::from_str(raw).unwrap()).unwrap();
        assert_eq!(
            balance(&usage),
            (88.88, "USD", Some("88.00 topped up + 0.88 granted"))
        );
        assert!(usage.notes.is_empty());
    }

    #[test]
    fn topped_up_only_has_no_detail() {
        let raw = r#"{"code": 20000, "status": true, "data": {
            "balance": "0", "chargeBalance": "12.50", "totalBalance": "12.50"}}"#;
        let usage = build_usage(serde_json::from_str(raw).unwrap()).unwrap();
        assert_eq!(balance(&usage), (12.5, "USD", None));
    }

    #[test]
    fn flags_exhaustion() {
        let raw = r#"{"code": 20000, "status": true, "data": {
            "balance": "0.00", "chargeBalance": "0.00", "totalBalance": "0.00"}}"#;
        let usage = build_usage(serde_json::from_str(raw).unwrap()).unwrap();
        assert_eq!(balance(&usage).0, 0.0);
        assert_eq!(usage.notes.len(), 1);
        assert_eq!(usage.notes[0].level, NoteLevel::Warn);
    }

    #[test]
    fn missing_data_is_a_note_and_errors_fail() {
        let usage =
            build_usage(serde_json::from_str(r#"{"code": 20000, "status": true}"#).unwrap())
                .unwrap();
        assert!(usage.meters.is_empty());
        assert_eq!(usage.notes[0].level, NoteLevel::Info);

        let err = build_usage(serde_json::from_str(r#"{"code": 30001, "status": false}"#).unwrap());
        assert!(matches!(err, Err(FetchError::Failed(m)) if m.contains("code 30001")));

        let garbage = r#"{"code": 20000, "status": true, "data": {"totalBalance": "n/a"}}"#;
        assert!(build_usage(serde_json::from_str(garbage).unwrap()).is_err());
    }
}
