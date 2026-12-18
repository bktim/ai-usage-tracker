use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Normalised usage snapshot for one provider.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Usage {
    pub plan: Option<String>,
    pub meters: Vec<Meter>,
    pub notes: Vec<Note>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Meter {
    pub label: String,
    #[serde(flatten)]
    pub kind: MeterKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MeterKind {
    /// A limit expressed as percent used (0–100).
    Percent {
        used_percent: f64,
        /// Extra context such as "123 / 300" or "$4.20 / $50.00".
        detail: Option<String>,
        resets_at: Option<DateTime<Utc>>,
        /// Length of the limit's time window, when known: drives the pace tick.
        #[serde(rename = "window_seconds")]
        window_secs: Option<i64>,
    },
    /// A quota that exists but has no cap.
    Unlimited,
    /// A prepaid balance.
    Balance {
        amount: f64,
        currency: String,
        detail: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Note {
    pub level: NoteLevel,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoteLevel {
    Info,
    Warn,
}

#[derive(Debug, Clone)]
pub enum FetchError {
    /// No credentials for this provider exist at all — the provider is hidden by default.
    NotConfigured(String),
    /// Credentials exist, but fetching usage failed.
    Failed(String),
}

impl Meter {
    pub fn percent(
        label: impl Into<String>,
        used_percent: f64,
        detail: Option<String>,
        resets_at: Option<DateTime<Utc>>,
    ) -> Self {
        // A non-finite value stays NaN, so `Usage::drop_invalid` can report it instead of
        // showing a made-up 0 %.
        let used_percent = if used_percent.is_finite() {
            used_percent.max(0.0)
        } else {
            f64::NAN
        };
        Meter {
            label: label.into(),
            kind: MeterKind::Percent {
                used_percent,
                detail,
                resets_at,
                window_secs: None,
            },
        }
    }

    /// Sets the length of a percent meter's window (ignored for other kinds or bad values).
    pub fn window(mut self, secs: Option<i64>) -> Self {
        if let MeterKind::Percent { window_secs, .. } = &mut self.kind {
            *window_secs = secs.filter(|s| *s > 0);
        }
        self
    }
}

/// Window lengths, in seconds.
pub const HOUR: i64 = 3_600;
pub const DAY: i64 = 86_400;
pub const WEEK: i64 = 7 * DAY;

impl Usage {
    /// Removes meters whose numbers are not real numbers (a provider sent NaN, say),
    /// noting each, so nothing shows a number the provider never gave.
    /// Returns how many were removed.
    pub fn drop_invalid(&mut self) -> usize {
        let mut dropped = Vec::new();
        self.meters.retain(|m| {
            let ok = match &m.kind {
                MeterKind::Percent { used_percent, .. } => used_percent.is_finite(),
                MeterKind::Balance { amount, .. } => amount.is_finite(),
                MeterKind::Unlimited => true,
            };
            if !ok {
                dropped.push(m.label.clone());
            }
            ok
        });
        let n = dropped.len();
        for label in dropped {
            self.note(
                NoteLevel::Warn,
                format!("{label}: the provider sent no valid number"),
            );
        }
        n
    }

    pub fn note(&mut self, level: NoteLevel, text: impl Into<String>) {
        self.notes.push(Note {
            level,
            text: text.into(),
        });
    }
}
