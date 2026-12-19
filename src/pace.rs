//! Pace: how far through its time window a limit is, so a bar can mark where usage would
//! be at an even rate. Shared by the terminal table and the menu-bar app.
//!
//! There is deliberately no "runs out in" forecast: usage is bursty, and near the top one
//! prompt can use whatever is left, so any projection is noise that cries wolf.

use chrono::{DateTime, Utc};

/// Providers round reset times up a little; a reset this much beyond a full window still
/// counts as a window that has just started.
const CLOCK_SKEW_SECS: f64 = 120.0;

/// Share of the window already elapsed, 0–1. `None` when the window is unknown or the
/// reset is not within one window from now.
pub fn elapsed(
    window_secs: Option<i64>,
    resets_at: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Option<f64> {
    let window = window_secs.filter(|w| *w > 0)? as f64;
    let remaining = (resets_at - now).num_seconds() as f64;
    if !(0.0..=window + CLOCK_SKEW_SECS).contains(&remaining) {
        return None;
    }
    let remaining = remaining.min(window);
    Some((window - remaining) / window)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    fn at(now: DateTime<Utc>, mins: i64) -> DateTime<Utc> {
        now + Duration::minutes(mins)
    }

    const H5: Option<i64> = Some(5 * 3600);

    #[test]
    fn share_of_window_elapsed() {
        let now = Utc::now();
        assert!((elapsed(H5, at(now, 150), now).unwrap() - 0.5).abs() < 1e-6);
        assert_eq!(elapsed(H5, at(now, 300), now), Some(0.0));
        // Unknown window, or a reset outside the window.
        assert!(elapsed(None, at(now, 60), now).is_none());
        assert!(elapsed(H5, at(now, 400), now).is_none());
    }

    #[test]
    fn reset_rounded_past_a_full_window_is_a_fresh_window() {
        let now = Utc::now();
        assert_eq!(elapsed(H5, at(now, 301), now), Some(0.0));
        assert!(elapsed(H5, at(now, 305), now).is_none());
    }
}
