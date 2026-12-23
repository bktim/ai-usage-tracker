//! MiniMax pay-as-you-go balance, from the documented Admin API endpoint
//! (platform.minimax.io/docs/api-reference/admin/account/balance). It needs an Admin Key;
//! ordinary MiniMax API keys can't read the balance.

use serde::Deserialize;

use super::{api_key, parse_amount, Ctx};
use crate::http;
use crate::model::{FetchError, Meter, MeterKind, NoteLevel, Usage};

const BALANCE_URL: &str = "https://api.minimax.io/v1/admin/balance";
const REAUTH_HINT: &str =
    "check MINIMAX_ADMIN_API_KEY (it must be an Admin Key from platform.minimax.io; ordinary API keys don't work here)";

/// Only the balance fields; the endpoint also returns the workspace id, which aiu
/// deliberately does not read.
#[derive(Deserialize)]
struct BalanceResponse {
    /// Cash plus vouchers plus overdraft limit, minus what is owed. May be negative.
    available_amount: String,
    cash_balance: String,
    voucher_balance: String,
    overdraft_limit: String,
    owed_amount: String,
    currency: String,
}

/// The name MiniMax's own docs use.
pub const KEY_ENV: &str = "MINIMAX_ADMIN_API_KEY";
/// Keychain item for a key pasted into the menu-bar app.
pub const KEYCHAIN_SERVICE: &str = "aiu: MiniMax Admin API key";

pub fn fetch(ctx: &Ctx) -> Result<Usage, FetchError> {
    let key = api_key(KEY_ENV, KEYCHAIN_SERVICE, ctx.timeout)?;
    let resp = http::send_mapped(
        ctx.client
            .get(BALANCE_URL)
            .bearer_auth(key)
            .header("Accept", "application/json"),
        REAUTH_HINT,
        server_error,
    )?;
    build_usage(http::read_json(resp)?)
}

/// Rejected keys and rate limits already get a helpful message from [`http::send_mapped`].
fn server_error(status: u16) -> Option<String> {
    (status >= 500).then(|| {
        format!("MiniMax could not report the balance (HTTP {status}) — try again in a few minutes")
    })
}

fn build_usage(resp: BalanceResponse) -> Result<Usage, FetchError> {
    let parse = |s: &str| {
        parse_amount(s).ok_or_else(|| FetchError::Failed(format!("unexpected balance \"{s}\"")))
    };
    let amount = parse(&resp.available_amount)?;
    let cash = parse(&resp.cash_balance)?;
    let voucher = parse(&resp.voucher_balance)?;
    let overdraft = parse(&resp.overdraft_limit)?;
    let owed = parse(&resp.owed_amount)?;

    let mut detail = format!("{cash:.2} cash");
    for (sign, part, name) in [
        ('+', voucher, "voucher"),
        ('+', overdraft, "overdraft limit"),
        ('-', owed, "owed"),
    ] {
        if part != 0.0 {
            detail.push_str(&format!(" {sign} {part:.2} {name}"));
        }
    }
    let has_split = [voucher, overdraft, owed].iter().any(|v| *v != 0.0);

    let mut usage = Usage::default();
    usage.meters.push(Meter {
        label: "Balance".into(),
        kind: MeterKind::Balance {
            amount,
            currency: resp.currency,
            detail: has_split.then_some(detail),
        },
    });
    if amount <= 0.0 {
        usage.note(
            NoteLevel::Warn,
            "balance exhausted — API calls will fail until you top up at platform.minimax.io",
        );
    }
    Ok(usage)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(raw: &str) -> Result<Usage, FetchError> {
        build_usage(serde_json::from_str(raw).unwrap())
    }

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

    // The first two fixtures are the documented examples.

    #[test]
    fn parses_documented_response() {
        let usage = usage(
            r#"{"group_id": "1900000000000000001", "available_amount": "152.35",
            "cash_balance": "102.35", "voucher_balance": "20.00", "overdraft_limit": "30.00",
            "owed_amount": "0.00", "currency": "USD", "balance_as_of": 1793548800}"#,
        )
        .unwrap();
        assert_eq!(
            balance(&usage),
            (
                152.35,
                "USD",
                Some("102.35 cash + 20.00 voucher + 30.00 overdraft limit")
            )
        );
        assert!(usage.notes.is_empty());
    }

    #[test]
    fn flags_overdue_balance() {
        let usage = usage(
            r#"{"group_id": "1900000000000000001", "available_amount": "-7.30",
            "cash_balance": "0.00", "voucher_balance": "2.00", "overdraft_limit": "3.00",
            "owed_amount": "12.30", "currency": "USD", "balance_as_of": 1793548800}"#,
        )
        .unwrap();
        assert_eq!(
            balance(&usage),
            (
                -7.3,
                "USD",
                Some("0.00 cash + 2.00 voucher + 3.00 overdraft limit - 12.30 owed")
            )
        );
        assert_eq!(usage.notes.len(), 1);
        assert_eq!(usage.notes[0].level, NoteLevel::Warn);
    }

    #[test]
    fn cash_only_has_no_detail() {
        let usage = usage(
            r#"{"available_amount": "12.50", "cash_balance": "12.50", "voucher_balance": "0.00",
            "overdraft_limit": "0.00", "owed_amount": "0.00", "currency": "USD"}"#,
        )
        .unwrap();
        assert_eq!(balance(&usage), (12.5, "USD", None));
    }

    #[test]
    fn unreadable_amount_fails() {
        let err = usage(
            r#"{"available_amount": "n/a", "cash_balance": "0.00", "voucher_balance": "0.00",
            "overdraft_limit": "0.00", "owed_amount": "0.00", "currency": "USD"}"#,
        );
        assert!(matches!(err, Err(FetchError::Failed(m)) if m.contains("n/a")));
    }

    #[test]
    fn server_errors_say_what_to_do() {
        let msg = server_error(500).unwrap();
        assert!(msg.contains("HTTP 500") && msg.contains("try again"));
        // Left to the shared messages: rejected key, rate limit.
        assert_eq!(server_error(401), None);
        assert_eq!(server_error(429), None);
    }
}
