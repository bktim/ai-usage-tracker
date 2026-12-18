//! What the menu contains, as plain data. The live menu (muda + AppKit styling) and the
//! `--tray-preview` image are both built from these entries.

use chrono::{DateTime, Local};
use clap::ValueEnum;

use crate::model::{FetchError, MeterKind, NoteLevel, Usage};
use crate::pace;
use crate::providers::ProviderId;
use crate::render::{exhausted, format_reset, format_until, percent, Report};

pub const ID_REFRESH: &str = "refresh";
pub const ID_QUIT: &str = "quit";
pub const ID_LOGIN: &str = "login";
pub const ID_TOGGLE: &str = "toggle:";
pub const ID_LOCKOUT: &str = "lockout";

#[derive(Debug, Clone, PartialEq)]
pub enum Entry {
    Item(Item),
    Separator,
    Submenu { text: String, children: Vec<Entry> },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub id: Option<String>,
    pub text: String,
    pub enabled: bool,
    /// `Some` makes this a checkable item.
    pub checked: Option<bool>,
    pub accelerator: Option<&'static str>,
    pub look: Option<Look>,
}

impl Item {
    fn new(text: impl Into<String>) -> Self {
        Item {
            id: None,
            text: text.into(),
            enabled: true,
            checked: None,
            accelerator: None,
            look: None,
        }
    }
}

/// A provider whose latest refresh failed, shown with its last good data.
pub struct Stale {
    pub error: String,
    /// When the data shown was fetched.
    pub since: DateTime<Local>,
}

/// Everything the menu needs to know.
pub struct State<'a> {
    pub enabled: &'a [ProviderId],
    pub reports: &'a [Report],
    pub stale: &'a [(ProviderId, Stale)],
    /// Last time any provider loaded.
    pub updated: Option<DateTime<Local>>,
    /// The latest refresh loaded nothing (offline, asleep, …).
    pub last_refresh_failed: bool,
    pub refreshing: bool,
    pub open_at_login: bool,
    /// Providers being checked after a click in Providers ▸.
    pub checking: &'a [ProviderId],
    /// Providers whose sign-in (in Terminal) aiu is waiting for.
    pub waiting: &'a [ProviderId],
    /// Providers last found without a login or key, enabled or not.
    pub not_set_up: &'a [ProviderId],
}

/// What Providers ▸ says about one provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// Enabled and set up: shown in the menu (ticked), even if its last refresh failed.
    Shown,
    /// Turned off by the user (unticked); clicking checks it and turns it on.
    Off,
    /// No login or key on this Mac: clicking opens setup.
    NotSetUp,
    Checking,
    WaitingForSignIn,
}

pub fn standing(s: &State, id: ProviderId) -> Standing {
    if s.checking.contains(&id) {
        return Standing::Checking;
    }
    if s.waiting.contains(&id) {
        return Standing::WaitingForSignIn;
    }
    match (s.enabled.contains(&id), s.not_set_up.contains(&id)) {
        (_, true) => Standing::NotSetUp,
        (true, false) => Standing::Shown,
        (false, false) => Standing::Off,
    }
}

pub fn entries(s: &State, now: DateTime<Local>) -> Vec<Entry> {
    let mut out = Vec::new();

    let not_set_up = |id: ProviderId| {
        s.reports
            .iter()
            .any(|r| r.id == id && matches!(r.outcome, Err(FetchError::NotConfigured(_))))
    };
    let visible: Vec<(ProviderId, Option<&Report>)> = s
        .enabled
        .iter()
        .filter(|&&id| !not_set_up(id))
        .map(|&id| (id, s.reports.iter().find(|r| r.id == id)))
        .collect();
    let disabled_text = |text: String| {
        Entry::Item(Item {
            enabled: false,
            ..Item::new(text)
        })
    };
    if let Some(l) = crate::lockout::lockout(s.reports) {
        out.push(Entry::Item(Item {
            id: Some(ID_LOCKOUT.into()),
            enabled: false,
            look: Some(Look::Suffixed {
                text: format!("⏳ {}", l.headline()),
                suffix: match (l.first, l.until) {
                    (Some(id), Some(t)) => format!(
                        "   {} back in {}",
                        id.short_name(),
                        crate::lockout::countdown(t, now.to_utc())
                    ),
                    _ => String::new(),
                },
            }),
            ..Item::new(crate::lockout::message(&l, now.to_utc()))
        }));
        out.push(Entry::Separator);
    }
    if s.enabled.is_empty() {
        out.push(disabled_text(
            "No providers enabled — choose some under Providers".into(),
        ));
    } else if visible.is_empty() {
        // Every enabled provider was checked and none has a login on this Mac.
        out.push(disabled_text(
            "No AI tool is signed in on this Mac yet.".into(),
        ));
        out.push(disabled_text("Set one up:".into()));
        for &id in s.enabled {
            let key = id.to_possible_value().expect("no skipped variants");
            out.push(Entry::Item(Item {
                id: Some(format!("{ID_TOGGLE}{}", key.get_name())),
                look: Some(Look::Logo(id)),
                ..Item::new(format!("Set Up {}…", id.short_name()))
            }));
        }
    }
    for (i, (id, report)) in visible.into_iter().enumerate() {
        if i > 0 {
            out.push(Entry::Separator);
        }
        let stale = s.stale.iter().find(|(p, _)| *p == id).map(|(_, st)| st);
        out.push(Entry::Item(Item {
            look: Some(Look::Card(card(id, report.map(|r| &r.outcome), stale, now))),
            ..Item::new(id.short_name())
        }));
    }

    let providers = ProviderId::ALL
        .into_iter()
        .map(|id| {
            let key = id.to_possible_value().expect("no skipped variants");
            let st = standing(s, id);
            let name = id.short_name();
            Entry::Item(Item {
                id: Some(format!("{ID_TOGGLE}{}", key.get_name())),
                text: match st {
                    Standing::Shown | Standing::Off => name.to_string(),
                    Standing::NotSetUp => format!("{name} — Set Up…"),
                    Standing::Checking => format!("{name} — checking…"),
                    Standing::WaitingForSignIn => format!("{name} — waiting for sign-in…"),
                },
                // Ticked only when it actually shows in the menu.
                checked: Some(st == Standing::Shown),
                enabled: st != Standing::Checking,
                look: Some(Look::Logo(id)),
                ..Item::new("")
            })
        })
        .collect();

    out.push(Entry::Separator);
    out.push(Entry::Submenu {
        text: "Providers".into(),
        children: providers,
    });
    out.push(Entry::Item(Item {
        id: Some(ID_LOGIN.into()),
        checked: Some(s.open_at_login),
        ..Item::new("Open at Login")
    }));
    out.push(Entry::Separator);
    let refresh_suffix = s.updated.map(|t| {
        let at = t.format("%H:%M");
        if s.last_refresh_failed {
            format!("   couldn't update — data from {at}")
        } else {
            format!("   updated {at}")
        }
    });
    out.push(Entry::Item(if s.refreshing {
        Item {
            id: Some(ID_REFRESH.into()),
            enabled: false,
            ..Item::new("Refreshing…")
        }
    } else {
        Item {
            id: Some(ID_REFRESH.into()),
            accelerator: Some("cmd+r"),
            look: refresh_suffix.map(|suffix| Look::Suffixed {
                text: "Refresh".into(),
                suffix,
            }),
            ..Item::new("Refresh")
        }
    }));
    out.push(Entry::Item(Item {
        id: Some(ID_QUIT.into()),
        accelerator: Some("cmd+q"),
        ..Item::new("Quit")
    }));
    out
}

/// Identifies top-level menu items across refreshes so an open menu can be updated in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Lockout,
    LockoutSeparator,
    CardSeparator(ProviderId),
    Card(ProviderId),
    Refresh,
    Other,
}

/// Assigns a stable [`Slot`] to each top-level entry in `entries`.
pub fn slots(entries: &[Entry]) -> Vec<Slot> {
    let mut out = Vec::with_capacity(entries.len());
    for (i, entry) in entries.iter().enumerate() {
        let slot = match entry {
            Entry::Item(Item { id: Some(id), .. }) if id == ID_LOCKOUT => Slot::Lockout,
            Entry::Item(Item { id: Some(id), .. }) if id == ID_REFRESH => Slot::Refresh,
            Entry::Item(Item {
                look: Some(Look::Card(card)),
                ..
            }) => Slot::Card(card.id),
            Entry::Separator => {
                if out.last() == Some(&Slot::Lockout) {
                    Slot::LockoutSeparator
                } else if let Some(Entry::Item(Item {
                    look: Some(Look::Card(card)),
                    ..
                })) = entries.get(i + 1)
                {
                    Slot::CardSeparator(card.id)
                } else {
                    Slot::Other
                }
            }
            _ => Slot::Other,
        };
        out.push(slot);
    }
    out
}

/// One in-place change to apply to an existing item in an open menu.
#[derive(Debug, Clone, PartialEq)]
pub enum LiveItemUpdate<'a> {
    Hide,
    ShowSeparator,
    Card(&'a Card),
    Text {
        text: &'a str,
        enabled: bool,
        look: Option<&'a Look>,
    },
}

/// Plans in-place updates for each item currently present in an open menu (`open_slots`) to
/// reflect `new_entries` without replacing or dismissing the menu.
pub fn plan_live_updates<'a>(
    open_slots: &[Slot],
    new_entries: &'a [Entry],
) -> Vec<(usize, LiveItemUpdate<'a>)> {
    let new_slots = slots(new_entries);
    let mut updates = Vec::new();
    for (idx, &slot) in open_slots.iter().enumerate() {
        match slot {
            Slot::Other => {}
            Slot::Lockout => match new_slots.iter().position(|&s| s == Slot::Lockout) {
                Some(new_idx) => {
                    if let Entry::Item(item) = &new_entries[new_idx] {
                        updates.push((
                            idx,
                            LiveItemUpdate::Text {
                                text: &item.text,
                                enabled: item.enabled,
                                look: item.look.as_ref(),
                            },
                        ));
                    }
                }
                None => updates.push((idx, LiveItemUpdate::Hide)),
            },
            Slot::LockoutSeparator | Slot::CardSeparator(_) => {
                if new_slots.contains(&slot) {
                    updates.push((idx, LiveItemUpdate::ShowSeparator));
                } else {
                    updates.push((idx, LiveItemUpdate::Hide));
                }
            }
            Slot::Card(id) => match new_slots.iter().position(|&s| s == Slot::Card(id)) {
                Some(new_idx) => {
                    if let Entry::Item(Item {
                        look: Some(Look::Card(card)),
                        ..
                    }) = &new_entries[new_idx]
                    {
                        updates.push((idx, LiveItemUpdate::Card(card)));
                    }
                }
                None => updates.push((idx, LiveItemUpdate::Hide)),
            },
            Slot::Refresh => {
                if let Some(Entry::Item(item)) = new_slots
                    .iter()
                    .position(|&s| s == Slot::Refresh)
                    .map(|i| &new_entries[i])
                {
                    updates.push((
                        idx,
                        LiveItemUpdate::Text {
                            text: &item.text,
                            enabled: item.enabled,
                            look: item.look.as_ref(),
                        },
                    ));
                }
            }
        }
    }
    updates
}

/// How one menu item looks beyond its plain title.
#[derive(Debug, Clone, PartialEq)]
pub enum Look {
    /// A provider card: header plus one row per limit, drawn as a native view.
    Card(Card),
    /// The provider's logo next to the item's own title.
    Logo(ProviderId),
    /// Text with a grey suffix, e.g. "Refresh   updated 14:02".
    Suffixed { text: String, suffix: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    pub id: ProviderId,
    pub name: &'static str,
    pub plan: Option<String>,
    /// Shown instead of rows while loading or after an error: (text, is_error).
    pub status: Option<(String, bool)>,
    pub rows: Vec<CardRow>,
    /// Lines under the rows: provider warnings, or why the data is not current.
    pub footer: Vec<(String, Tone)>,
    pub tooltip: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Secondary,
    Warn,
    Alert,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CardRow {
    pub label: String,
    /// "32%", "USD 4.20", "unlimited".
    pub value: String,
    /// Colours the value and bar by severity.
    pub used: Option<f64>,
    /// Value in red regardless of `used` (e.g. an empty balance).
    pub alert: bool,
    /// Bar fill 0–1, and the pace tick (share of the window elapsed).
    pub bar: Option<(f64, Option<f64>)>,
    /// Text after the value, in styled runs: "↻ 2h 11m" or "123 / 300 · ↻ 14d 0h".
    pub time: Vec<(String, Tone)>,
    pub tooltip: Option<String>,
}

/// "5-hour" stays as is; pooled labels shorten their window: "Claude/GPT Weekly" →
/// "Claude/GPT week", so they fit the label column.
fn row_label(label: &str) -> String {
    match crate::summary::split_label(label) {
        (pool, window) if !pool.is_empty() && !window.is_empty() => format!("{pool} {window}"),
        _ => label.to_string(),
    }
}

/// An error message as a sentence: "Authentication rejected (HTTP 401) — …".
fn sentence(msg: &str) -> String {
    let mut chars = msg.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => "Unknown error".into(),
    }
}

/// The card for one provider.
pub fn card(
    id: ProviderId,
    outcome: Option<&Result<Usage, FetchError>>,
    stale: Option<&Stale>,
    now: DateTime<Local>,
) -> Card {
    let mut card = Card {
        id,
        name: id.short_name(),
        plan: None,
        status: None,
        rows: Vec::new(),
        footer: Vec::new(),
        tooltip: None,
    };
    let usage = match outcome {
        None => {
            card.status = Some(("Loading…".into(), false));
            return card;
        }
        Some(Err(FetchError::Failed(m) | FetchError::NotConfigured(m))) => {
            card.status = Some((sentence(m), true));
            card.tooltip = Some(m.clone());
            return card;
        }
        Some(Ok(u)) => u,
    };
    card.plan = usage.plan.clone();
    for note in &usage.notes {
        card.footer.push(match note.level {
            NoteLevel::Warn => (format!("⚠ {}", sentence(&note.text)), Tone::Warn),
            NoteLevel::Info => (sentence(&note.text), Tone::Secondary),
        });
    }
    if let Some(st) = stale {
        let when = if st.since.date_naive() == now.date_naive() {
            st.since.format("%H:%M").to_string()
        } else {
            st.since.format("%a %H:%M").to_string()
        };
        card.footer.push((
            format!("⚠ Couldn't refresh — showing data from {when}"),
            Tone::Warn,
        ));
        card.tooltip = Some(st.error.clone());
    }

    for m in &usage.meters {
        let row = match &m.kind {
            MeterKind::Percent {
                used_percent,
                detail,
                resets_at,
                window_secs,
            } => {
                let used = *used_percent;
                let reset = resets_at.map(|t| t.with_timezone(&Local));
                let elapsed = resets_at.and_then(|t| pace::elapsed(*window_secs, t, now.to_utc()));
                let reached = exhausted(used);

                // "123 / 300" or "$4.20 / $50.00" first, then the time to reset.
                let mut time: Vec<(String, Tone)> = detail
                    .clone()
                    .map(|d| (d, Tone::Secondary))
                    .into_iter()
                    .collect();
                if let Some(at) = reset {
                    // Used up: the reset is what matters now.
                    let tone = if reached {
                        Tone::Alert
                    } else {
                        Tone::Secondary
                    };
                    let sep = if time.is_empty() { "" } else { " · " };
                    time.push((format!("{sep}↻ {}", format_until(at, now)), tone));
                }

                let mut tip = vec![if reached {
                    format!("{}: limit reached", m.label)
                } else {
                    format!("{}: {} used", m.label, percent(used))
                }];
                tip.extend(detail.clone());
                if let Some(e) = elapsed {
                    tip.push(format!(
                        "{:.0}% of this window has passed; the tick marks that even pace.",
                        e * 100.0
                    ));
                }
                if let Some(at) = reset {
                    tip.push(format_reset(at, now).replace("resets", "Resets"));
                }
                CardRow {
                    label: row_label(&m.label),
                    value: percent(used),
                    used: Some(used),
                    alert: false,
                    bar: Some(((used / 100.0).clamp(0.0, 1.0), elapsed)),
                    time,
                    tooltip: Some(tip.join("\n")),
                }
            }
            MeterKind::Unlimited => CardRow {
                label: m.label.clone(),
                value: "unlimited".into(),
                used: None,
                alert: false,
                bar: None,
                time: Vec::new(),
                tooltip: None,
            },
            MeterKind::Balance {
                amount,
                currency,
                detail,
            } => CardRow {
                label: m.label.clone(),
                value: format!("{currency} {amount:.2}"),
                used: None,
                alert: *amount <= 0.0,
                bar: None,
                time: detail
                    .clone()
                    .map(|d| (d, Tone::Secondary))
                    .into_iter()
                    .collect(),
                tooltip: detail.clone(),
            },
        };
        card.rows.push(row);
    }
    if card.rows.is_empty() && card.footer.is_empty() {
        card.status = Some(("No usage data reported".into(), false));
    }
    card
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Meter;

    #[test]
    fn card_has_a_row_per_limit_with_bar_pace_and_reset() {
        let now = Local::now();
        let in_mins = |m| Some(now.to_utc() + chrono::Duration::minutes(m));
        let usage = Usage {
            plan: Some("Plus".into()),
            meters: vec![
                // Half the window gone, 80 % used: runs out before reset.
                Meter::percent("5-hour", 80.0, None, in_mins(150)).window(Some(5 * 3600)),
                Meter::percent("Weekly", 10.0, None, in_mins(6 * 1440)).window(Some(7 * 86_400)),
                Meter {
                    label: "Credits".into(),
                    kind: MeterKind::Unlimited,
                },
            ],
            notes: vec![],
        };
        let c = card(ProviderId::Codex, Some(&Ok(usage)), None, now);
        assert_eq!(c.name, "Codex");
        assert_eq!(c.plan.as_deref(), Some("Plus"));
        assert!(c.status.is_none());
        let labels: Vec<_> = c
            .rows
            .iter()
            .map(|r| (r.label.as_str(), r.value.as_str()))
            .collect();
        assert_eq!(
            labels,
            [
                ("5-hour", "80%"),
                ("Weekly", "10%"),
                ("Credits", "unlimited")
            ]
        );

        let (fill, tick) = c.rows[0].bar.unwrap();
        assert!((fill - 0.8).abs() < 1e-9);
        assert!((tick.unwrap() - 0.5).abs() < 0.01);
        // No forecast: ahead of pace still just shows the reset.
        assert_eq!(c.rows[0].time, [("↻ 2h 30m".into(), Tone::Secondary)]);
        assert!(c.rows[0]
            .tooltip
            .as_deref()
            .unwrap()
            .contains("50% of this window"));

        let time = &c.rows[1].time;
        assert_eq!(time.len(), 1);
        assert_eq!(time[0].1, Tone::Secondary);
        assert_eq!(time[0].0, "↻ 6d 0h");
        assert!(c.rows[2].bar.is_none());
    }

    #[test]
    fn reached_limits_show_a_red_reset_and_details_show_inline() {
        let now = Local::now();
        let in_days = |d| Some(now.to_utc() + chrono::Duration::days(d));
        let usage = Usage {
            meters: vec![
                // Providers report 99.46 % when one more prompt uses it up.
                Meter::percent("Weekly", 99.6, None, in_days(1)).window(Some(7 * 86_400)),
                Meter::percent(
                    "Premium requests",
                    41.0,
                    Some("123 / 300".into()),
                    in_days(14),
                )
                .window(Some(30 * 86_400)),
                Meter::percent("5-hour", 99.7, None, None),
            ],
            ..Default::default()
        };
        let c = card(ProviderId::Copilot, Some(&Ok(usage)), None, now);
        assert_eq!(c.rows[0].value, "100%");
        assert_eq!(c.rows[0].time, [("↻ 1d 0h".into(), Tone::Alert)]);
        assert!(c.rows[0]
            .tooltip
            .as_deref()
            .unwrap()
            .contains("limit reached"));
        assert_eq!(c.rows[1].time[0], ("123 / 300".into(), Tone::Secondary));
        assert_eq!(c.rows[1].time[1].0, " · ↻ 14d 0h");
        assert!(
            c.rows[1].bar.unwrap().1.is_some(),
            "Copilot gets a pace tick"
        );
        assert_eq!(c.rows[2].value, "100%");
    }

    #[test]
    fn warnings_and_stale_data_show_in_the_footer() {
        let now = Local::now();
        let mut usage = Usage {
            meters: vec![Meter::percent("5-hour", 10.0, None, None)],
            ..Default::default()
        };
        usage.note(NoteLevel::Warn, "balance exhausted");
        let stale = Stale {
            error: "could not connect (offline?)".into(),
            since: now,
        };
        let c = card(ProviderId::Deepseek, Some(&Ok(usage)), Some(&stale), now);
        assert_eq!(c.footer[0], ("⚠ Balance exhausted".into(), Tone::Warn));
        assert!(c.footer[1]
            .0
            .starts_with("⚠ Couldn't refresh — showing data from "));
        assert_eq!(c.tooltip.as_deref(), Some("could not connect (offline?)"));
    }

    #[test]
    fn pooled_labels_shorten_their_window() {
        assert_eq!(row_label("5-hour"), "5-hour");
        assert_eq!(row_label("Weekly"), "Weekly");
        assert_eq!(row_label("Claude/GPT Weekly"), "Claude/GPT week");
        assert_eq!(row_label("Weekly Opus"), "Opus week");
        assert_eq!(row_label("Premium requests"), "Premium requests");
    }

    #[test]
    fn failed_and_loading_cards_show_a_status() {
        let now = Local::now();
        let failed = card(
            ProviderId::Grok,
            Some(&Err(FetchError::Failed("request timed out".into()))),
            None,
            now,
        );
        assert_eq!(failed.status, Some(("Request timed out".into(), true)));
        assert_eq!(failed.tooltip.as_deref(), Some("request timed out"));
        assert_eq!(
            card(ProviderId::Grok, None, None, now).status,
            Some(("Loading…".into(), false))
        );
    }

    #[test]
    fn unconfigured_providers_are_never_ticked_and_offer_setup() {
        let reports = [Report {
            id: ProviderId::Grok,
            outcome: Err(FetchError::NotConfigured("no login".into())),
        }];
        let state = State {
            enabled: &[ProviderId::Grok],
            reports: &reports,
            stale: &[],
            updated: None,
            last_refresh_failed: false,
            refreshing: false,
            open_at_login: false,
            checking: &[],
            waiting: &[],
            not_set_up: &[ProviderId::Grok],
        };
        let entries = entries(&state, Local::now());
        let Entry::Item(first) = &entries[0] else {
            panic!("no empty-state text");
        };
        assert!(!first.enabled);
        assert!(
            first.text.contains("No AI tool is signed in"),
            "{}",
            first.text
        );
        // The empty state offers setup, clickably.
        assert!(entries.iter().any(|e| matches!(e,
            Entry::Item(Item { text, enabled: true, id: Some(_), .. }) if text == "Set Up Grok…")));
        let Some(Entry::Submenu { children, .. }) =
            entries.iter().find(|e| matches!(e, Entry::Submenu { .. }))
        else {
            panic!("no Providers submenu");
        };
        // Enabled in the config but not working: no tick, and a way to set it up.
        let grok = |e: &Entry| match e {
            Entry::Item(i) if i.text.starts_with("Grok") => {
                Some((i.text.clone(), i.checked, i.enabled))
            }
            _ => None,
        };
        assert_eq!(
            children.iter().find_map(grok),
            Some(("Grok — Set Up…".into(), Some(false), true))
        );
        // While checking, and while waiting for a sign-in in Terminal.
        let checking = State {
            checking: &[ProviderId::Grok],
            ..state
        };
        let entries = super::entries(&checking, Local::now());
        let Some(Entry::Submenu { children, .. }) =
            entries.iter().find(|e| matches!(e, Entry::Submenu { .. }))
        else {
            panic!("no Providers submenu");
        };
        assert_eq!(
            children.iter().find_map(grok),
            Some(("Grok — checking…".into(), Some(false), false))
        );
        let waiting = State {
            waiting: &[ProviderId::Grok],
            ..state
        };
        assert_eq!(
            standing(&waiting, ProviderId::Grok),
            Standing::WaitingForSignIn
        );
        // Turned off but set up: plain unticked; turned on and working: ticked.
        let off = State {
            enabled: &[],
            not_set_up: &[],
            ..state
        };
        assert_eq!(standing(&off, ProviderId::Grok), Standing::Off);
        let shown = State {
            not_set_up: &[],
            ..state
        };
        assert_eq!(standing(&shown, ProviderId::Grok), Standing::Shown);

        // Nothing enabled at all is a different message.
        let none = State {
            enabled: &[],
            ..state
        };
        let entries = super::entries(&none, Local::now());
        assert!(matches!(&entries[0],
            Entry::Item(Item { text, .. }) if text.starts_with("No providers enabled")));
    }

    #[test]
    fn refresh_item_reports_progress_and_failure() {
        let now = Local::now();
        let base = State {
            enabled: &[],
            reports: &[],
            stale: &[],
            updated: Some(now),
            last_refresh_failed: false,
            refreshing: true,
            open_at_login: false,
            checking: &[],
            waiting: &[],
            not_set_up: &[],
        };
        let find = |s: &State| {
            entries(s, now).into_iter().find_map(|e| match e {
                Entry::Item(i) if i.text.starts_with("Refresh") => Some(i),
                _ => None,
            })
        };
        let item = find(&base).unwrap();
        assert_eq!(item.text, "Refreshing…");
        assert!(!item.enabled);
        let failed = State {
            refreshing: false,
            last_refresh_failed: true,
            ..base
        };
        match find(&failed).unwrap().look {
            Some(Look::Suffixed { suffix, .. }) => assert!(suffix.contains("couldn't update")),
            _ => panic!("no suffix"),
        }
    }
}
