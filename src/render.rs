use std::fmt::Write as _;

use chrono::{DateTime, Datelike, Local, TimeZone, Utc};
use serde::Serialize;

use crate::model::{FetchError, MeterKind, NoteLevel, Usage};
use crate::pace;
use crate::providers::ProviderId;

#[derive(Clone)]
pub struct Report {
    pub id: ProviderId,
    pub outcome: Result<Usage, FetchError>,
}

const BAR_WIDTH: usize = 24;
const INDENT: &str = "    ";

#[derive(Clone, Copy)]
pub struct Style {
    pub color: bool,
    /// Terminal width in columns, if known: the table shrinks to fit it.
    pub width: Option<usize>,
}

/// Narrowest the bar gets when fitting a narrow terminal.
const MIN_BAR_WIDTH: usize = 10;

/// How the table is laid out; [`text`] picks the widest that fits.
#[derive(Clone, Copy)]
struct Layout {
    bar_w: usize,
    /// Reset times without the absolute time: "↻ 2h 47m" instead of "↻ 2h 47m (16:42)".
    compact: bool,
}

impl Style {
    fn paint(self, code: &str, text: &str) -> String {
        if self.color && !text.is_empty() {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_string()
        }
    }
    fn bold(self, t: &str) -> String {
        self.paint("1", t)
    }
    fn dim(self, t: &str) -> String {
        self.paint("2", t)
    }
    fn red(self, t: &str) -> String {
        self.paint("31", t)
    }
    fn yellow(self, t: &str) -> String {
        self.paint("33", t)
    }
    fn severity(self, used_percent: f64, t: &str) -> String {
        let code = match severity(used_percent) {
            Severity::Critical => "31",
            Severity::Warn => "33",
            Severity::Ok => "32",
        };
        self.paint(code, t)
    }
}

/// Visible width of `s` in terminal columns (our output is ASCII plus single-width symbols).
fn width(s: &str) -> usize {
    s.chars().count()
}

pub fn text(reports: &[&Report], style: Style) -> String {
    let now = Local::now();
    let full = Layout {
        bar_w: BAR_WIDTH,
        compact: false,
    };
    let Some(cols) = style.width else {
        return render_all(reports, style, full, now);
    };
    // Measure without colour codes; shrink the bar, then drop absolute reset times.
    let plain = Style {
        color: false,
        ..style
    };
    let widest = |layout| {
        render_all(reports, plain, layout, now)
            .lines()
            .map(width)
            .max()
            .unwrap_or(0)
    };
    let mut layout = full;
    for compact in [false, true] {
        layout = Layout {
            bar_w: BAR_WIDTH,
            compact,
        };
        let over = widest(layout).saturating_sub(cols);
        layout.bar_w = BAR_WIDTH.saturating_sub(over).max(MIN_BAR_WIDTH);
        if widest(layout) <= cols {
            break;
        }
    }
    render_all(reports, style, layout, now)
}

fn render_all(reports: &[&Report], style: Style, layout: Layout, now: DateTime<Local>) -> String {
    let usages = || reports.iter().filter_map(|r| r.outcome.as_ref().ok());

    // A shared label width keeps bars aligned across providers.
    let label_w = usages()
        .flat_map(|u| &u.meters)
        .map(|m| width(&m.label))
        .max()
        .unwrap_or(0)
        .max(6);
    // Plans sit right-aligned at the end of the percent column.
    let table_w = width(INDENT) + label_w + 2 + layout.bar_w + 2 + 4;

    let mut out = String::new();
    let mut any_tick = false;
    for (i, report) in reports.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let name = report.id.display_name();
        match &report.outcome {
            Ok(usage) => {
                let plan = usage.plan.as_deref().unwrap_or("");
                let gap = table_w.saturating_sub(2 + width(name) + width(plan)).max(2);
                if plan.is_empty() {
                    let _ = writeln!(out, "  {}", style.bold(name));
                } else {
                    let _ = writeln!(
                        out,
                        "  {}{}{}",
                        style.bold(name),
                        " ".repeat(gap),
                        style.dim(plan)
                    );
                }
                any_tick |= render_usage(&mut out, usage, label_w, layout, now, style);
            }
            Err(FetchError::Failed(msg)) => {
                let _ = writeln!(out, "  {}", style.bold(name));
                let _ = writeln!(out, "{INDENT}{}", style.red(&format!("✗ {msg}")));
            }
            Err(FetchError::NotConfigured(reason)) => {
                let _ = writeln!(out, "  {}", style.dim(name));
                let hint = format!("not configured: {reason} — {}", report.id.setup_hint());
                let _ = writeln!(out, "{INDENT}{}", style.dim(&hint));
            }
        }
    }
    if let Some(l) = crate::lockout::lockout(reports.iter().copied()) {
        let _ = write!(
            out,
            "\n  {}\n",
            style.yellow(&format!("⏳ {}", crate::lockout::message(&l, Utc::now())))
        );
    }
    if any_tick {
        let _ = write!(
            out,
            "\n  {}\n",
            style.dim("┃ = even pace: past it, you're using the limit faster than its window")
        );
    }
    out
}

/// Renders one provider's meters; returns whether any bar has a pace tick.
fn render_usage(
    out: &mut String,
    usage: &Usage,
    label_w: usize,
    layout: Layout,
    now: DateTime<Local>,
    style: Style,
) -> bool {
    // Details ("12 / 300") only line up within a provider, so others don't get a blank gap.
    let detail_w = usage
        .meters
        .iter()
        .filter_map(|m| match &m.kind {
            MeterKind::Percent {
                detail: Some(d), ..
            } => Some(width(d)),
            _ => None,
        })
        .max()
        .unwrap_or(0);

    if usage.meters.is_empty() && usage.notes.is_empty() {
        let _ = writeln!(out, "{INDENT}{}", style.dim("no usage data reported"));
    }

    let mut any_tick = false;
    for meter in &usage.meters {
        let mut line = format!("{INDENT}{:<label_w$}  ", meter.label);
        match &meter.kind {
            MeterKind::Percent {
                used_percent,
                detail,
                resets_at,
                window_secs,
            } => {
                let used = *used_percent;
                let tick = resets_at.and_then(|t| pace::elapsed(*window_secs, t, now.to_utc()));
                any_tick |= tick.is_some();
                line += &bar(used, tick, layout.bar_w, style);
                line += "  ";
                line += &style.severity(used, &format!("{:>4}", percent(used)));
                if detail_w > 0 {
                    let _ = write!(
                        line,
                        "  {}",
                        style.dim(&format!("{:<detail_w$}", detail.as_deref().unwrap_or("")))
                    );
                }
                let reset = resets_at.map(|at| {
                    let at = at.with_timezone(&Local);
                    if layout.compact {
                        format!("↻ {}", format_until(at, now))
                    } else {
                        format_reset(at, now)
                            .replacen("resets in ", "↻ ", 1)
                            .replacen("resetting now", "↻ now", 1)
                    }
                });
                let status = exhausted(used).then(|| style.red("limit reached"));
                match (status, reset) {
                    (Some(st), Some(r)) => {
                        let _ = write!(line, "  {st}{}", style.dim(&format!(" · {r}")));
                    }
                    (Some(st), None) => {
                        let _ = write!(line, "  {st}");
                    }
                    (None, Some(r)) => {
                        let _ = write!(line, "  {}", style.dim(&r));
                    }
                    (None, None) => {}
                }
            }
            MeterKind::Unlimited => line += &style.dim("unlimited"),
            MeterKind::Balance {
                amount,
                currency,
                detail,
            } => {
                let value = format!("{currency} {amount:.2}");
                line += &if *amount <= 0.0 {
                    style.red(&value)
                } else {
                    style.bold(&value)
                };
                if let Some(d) = detail {
                    line += "  ";
                    line += &style.dim(&format!("({d})"));
                }
            }
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }

    for note in &usage.notes {
        let line = match note.level {
            NoteLevel::Warn => style.yellow(&format!("⚠ {}", note.text)),
            NoteLevel::Info => style.dim(&note.text),
        };
        let _ = writeln!(out, "{INDENT}{line}");
    }
    any_tick
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Ok,
    Warn,
    Critical,
}

pub fn severity(used_percent: f64) -> Severity {
    if used_percent >= 90.0 {
        Severity::Critical
    } else if used_percent >= 70.0 {
        Severity::Warn
    } else {
        Severity::Ok
    }
}

/// `━━━━━━━━┃━━─────────────`: heavy line for the used share (coloured by severity), light
/// line for the rest, and `┃` where an even pace through the window would be. The two line
/// weights keep it readable without colour.
fn bar(used_percent: f64, tick: Option<f64>, bar_w: usize, style: Style) -> String {
    let fraction = (used_percent / 100.0).clamp(0.0, 1.0);
    let filled = ((fraction * bar_w as f64).round() as usize).min(bar_w);
    let tick = tick.map(|t| ((t.clamp(0.0, 1.0) * bar_w as f64) as usize).min(bar_w - 1));
    let mut out = String::new();
    let mut run = String::new();
    let mut run_filled = true;
    let flush = |out: &mut String, run: &mut String, filled: bool| {
        if !run.is_empty() {
            *out += &if filled {
                style.severity(used_percent, run)
            } else {
                style.dim(run)
            };
            run.clear();
        }
    };
    for i in 0..bar_w {
        if Some(i) == tick {
            flush(&mut out, &mut run, run_filled);
            out += &style.bold("┃");
            continue;
        }
        let is_filled = i < filled;
        if is_filled != run_filled {
            flush(&mut out, &mut run, run_filled);
            run_filled = is_filled;
        }
        run.push(if is_filled { '━' } else { '─' });
    }
    flush(&mut out, &mut run, run_filled);
    out
}

/// "resets in 2h 30m (16:42)", "resets in 4d 18h (Wed 09:12)", "resets in 14d 10h (Nov 1)".
pub fn format_reset<Tz: TimeZone>(at: DateTime<Tz>, now: DateTime<Tz>) -> String
where
    Tz::Offset: std::fmt::Display,
{
    let secs = at.clone().signed_duration_since(now.clone()).num_seconds();
    if secs <= 0 {
        return "resetting now".into();
    }
    let rel = format_until(at.clone(), now.clone());
    // Providers report resets like 03:59:59.8; show the minute they round to.
    let at = at + chrono::Duration::seconds(30);
    let abs = if at.date_naive() == now.date_naive() {
        at.format("%H:%M").to_string()
    } else if secs < 7 * 86_400 {
        at.format("%a %H:%M").to_string()
    } else if at.year() == now.year() {
        at.format("%b %-d").to_string()
    } else {
        at.format("%b %-d %Y").to_string()
    };
    format!("resets in {rel} ({abs})")
}

/// Time left until `at`, rounded to the nearest minute like the clock time next to it:
/// "2h 0m" rather than "1h 59m" for 11:59:59.8 at 10:00. "now" once it has passed.
pub fn format_until<Tz: TimeZone>(at: DateTime<Tz>, now: DateTime<Tz>) -> String {
    match at.signed_duration_since(now).num_seconds() {
        s if s <= 0 => "now".into(),
        s if s < 60 => format_duration(s as u64),
        s => format_duration((s as u64 + 30) / 60 * 60),
    }
}

/// Whether a limit counts as used up. Providers report fractions like 99.46 % for a limit
/// that one more prompt will exhaust, so anything from 99.5 % on is treated as reached.
pub fn exhausted(used: f64) -> bool {
    used >= 99.5
}

/// "42%". Shows "100%" exactly when [`exhausted`] says the limit is reached.
pub fn percent(used: f64) -> String {
    if exhausted(used) {
        "100%".into()
    } else {
        format!("{:.0}%", used.round().min(99.0))
    }
}

pub fn format_duration(secs: u64) -> String {
    let (d, h, m) = (secs / 86_400, secs % 86_400 / 3_600, secs % 3_600 / 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m}m")
    } else if m > 0 {
        format!("{m}m")
    } else {
        "<1m".into()
    }
}

#[derive(Serialize)]
struct JsonReport<'a> {
    id: ProviderId,
    name: &'static str,
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none", flatten)]
    usage: Option<&'a Usage>,
    /// With status "error": when the numbers in `usage` (the last good ones) were fetched.
    #[serde(skip_serializing_if = "Option::is_none")]
    usage_from: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    setup_hint: Option<&'static str>,
}

#[derive(Serialize)]
struct JsonOutput<'a> {
    generated_at: DateTime<Utc>,
    providers: Vec<JsonReport<'a>>,
}

pub fn json(reports: &[&Report], last_good: &crate::snapshot::LastGood) -> String {
    let providers: Vec<JsonReport> = reports
        .iter()
        .map(|r| {
            let mut usage_from = None;
            let (status, usage, error, setup_hint) = match &r.outcome {
                Ok(u) => ("ok", Some(u), None, None),
                Err(FetchError::Failed(m)) => {
                    let good = last_good.get(&r.id);
                    usage_from = good.map(|(at, _)| *at);
                    ("error", good.map(|(_, u)| u), Some(m.as_str()), None)
                }
                Err(FetchError::NotConfigured(m)) => (
                    "not_configured",
                    None,
                    Some(m.as_str()),
                    Some(r.id.setup_hint()),
                ),
            };
            JsonReport {
                id: r.id,
                name: r.id.display_name(),
                status,
                usage,
                usage_from,
                error,
                setup_hint,
            }
        })
        .collect();
    let now = Utc::now();
    let output = JsonOutput {
        generated_at: now,
        providers,
    };
    let mut value = serde_json::to_value(&output).expect("report serialization cannot fail");
    add_pace(&mut value, now);
    serde_json::to_string_pretty(&value).expect("report serialization cannot fail")
}

/// Adds `"window_elapsed": 0.43` (share of the window gone) to each percent meter whose
/// window and reset time are known.
fn add_pace(value: &mut serde_json::Value, now: DateTime<Utc>) {
    let meters = value["providers"]
        .as_array_mut()
        .into_iter()
        .flatten()
        .filter_map(|p| p.get_mut("meters").and_then(|m| m.as_array_mut()))
        .flatten();
    for m in meters {
        let (Some(window), Some(reset)) = (
            m["window_seconds"].as_i64(),
            m["resets_at"]
                .as_str()
                .and_then(|t| t.parse::<DateTime<Utc>>().ok()),
        ) else {
            continue;
        };
        if let Some(e) = pace::elapsed(Some(window), reset, now) {
            m["window_elapsed"] = serde_json::json!((e * 1000.0).round() / 1000.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Meter;
    // UTC keeps the test independent of the machine's time zone and DST transitions.
    fn local(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap()
    }

    #[test]
    fn reset_formatting() {
        let now = local(2026, 10, 17, 10, 0);
        assert_eq!(
            format_reset(local(2026, 10, 17, 12, 30), now),
            "resets in 2h 30m (12:30)"
        );
        assert_eq!(
            format_reset(local(2026, 10, 18, 9, 0), now),
            "resets in 23h 0m (Sun 09:00)"
        );
        assert_eq!(
            format_reset(local(2026, 10, 21, 16, 0), now),
            "resets in 4d 6h (Wed 16:00)"
        );
        assert_eq!(
            format_reset(local(2026, 11, 1, 10, 0), now),
            "resets in 15d 0h (Nov 1)"
        );
        assert_eq!(
            format_reset(local(2027, 1, 2, 10, 0), now),
            "resets in 77d 0h (Jan 2 2027)"
        );
        assert_eq!(format_reset(now, now), "resetting now");
        let almost_noon = local(2026, 10, 17, 11, 59) + chrono::Duration::milliseconds(59_800);
        assert_eq!(format_reset(almost_noon, now), "resets in 2h 0m (12:00)");
        assert_eq!(
            format_reset(now + chrono::Duration::seconds(20), now),
            "resets in <1m (10:00)"
        );
    }

    #[test]
    fn bar_rounds_clamps_and_marks_pace() {
        let plain = Style {
            color: false,
            width: None,
        };
        assert_eq!(bar(0.0, None, 24, plain), "─".repeat(24));
        assert_eq!(
            bar(50.0, None, 24, plain),
            format!("{}{}", "━".repeat(12), "─".repeat(12))
        );
        assert_eq!(bar(140.0, None, 24, plain), "━".repeat(24));
        assert_eq!(
            bar(25.0, Some(0.5), 24, plain),
            format!("{}{}┃{}", "━".repeat(6), "─".repeat(6), "─".repeat(11))
        );
        assert_eq!(bar(50.0, Some(1.0), 24, plain).chars().last(), Some('┃'));
        assert_eq!(bar(50.0, None, 10, plain).chars().count(), 10);
    }

    #[test]
    fn percent_never_rounds_up_to_a_used_up_limit() {
        assert_eq!(percent(42.4), "42%");
        assert_eq!(percent(99.4), "99%");
        assert_eq!(percent(99.46), "99%");
        assert_eq!(percent(99.6), "100%");
        assert!(exhausted(99.6) && !exhausted(99.46));
        assert_eq!(percent(100.0), "100%");
        assert_eq!(percent(104.0), "100%");
    }

    #[test]
    fn table_fits_narrow_terminals() {
        let now = Utc::now();
        let reports = [Report {
            id: ProviderId::Copilot,
            outcome: Ok(Usage {
                plan: Some("Pro".into()),
                meters: vec![Meter::percent(
                    "Premium requests",
                    80.0,
                    Some("240 / 300".into()),
                    Some(now + chrono::Duration::days(3)),
                )
                .window(Some(30 * 86_400))],
                notes: vec![],
            }),
        }];
        let refs: Vec<&Report> = reports.iter().collect();
        let wide = text(
            &refs,
            Style {
                color: false,
                width: None,
            },
        );
        let widest = |s: &str| s.lines().map(width).max().unwrap();
        assert!(widest(&wide) > 80, "{wide}");
        let narrow = text(
            &refs,
            Style {
                color: false,
                width: Some(80),
            },
        );
        assert!(widest(&narrow) <= 80, "{narrow}");
        assert!(narrow.contains('━'));
    }

    #[test]
    fn json_adds_pace_to_windowed_limits() {
        let now = Utc::now();
        let reports = [Report {
            id: ProviderId::Codex,
            outcome: Ok(Usage {
                plan: None,
                meters: vec![
                    Meter::percent(
                        "5-hour",
                        80.0,
                        None,
                        Some(now + chrono::Duration::minutes(150)),
                    )
                    .window(Some(5 * 3600)),
                    Meter::percent("Premium requests", 10.0, None, None),
                ],
                notes: vec![],
            }),
        }];
        let refs: Vec<&Report> = reports.iter().collect();
        let v: serde_json::Value = serde_json::from_str(&json(&refs, &Default::default())).unwrap();
        let meters = &v["providers"][0]["meters"];
        assert!((meters[0]["window_elapsed"].as_f64().unwrap() - 0.5).abs() < 0.01);
        assert!(meters[1].get("window_elapsed").is_none());
    }

    #[test]
    fn json_keeps_a_failure_a_failure_beside_its_last_good_numbers() {
        let at = Utc::now() - chrono::Duration::minutes(20);
        let report = Report {
            id: ProviderId::Claude,
            outcome: Err(FetchError::Failed("offline".into())),
        };
        let good = Usage {
            meters: vec![Meter::percent("5-hour", 30.0, None, None)],
            ..Default::default()
        };
        let last_good = [(ProviderId::Claude, (at, good))].into();
        let v: serde_json::Value = serde_json::from_str(&json(&[&report], &last_good)).unwrap();
        let p = &v["providers"][0];
        assert_eq!(p["status"], "error");
        assert_eq!(p["error"], "offline");
        assert_eq!(p["meters"][0]["used_percent"], 30.0);
        assert!(p["usage_from"].is_string());
    }

    #[test]
    fn columns_align_across_providers() {
        let reports = [
            Report {
                id: ProviderId::Claude,
                outcome: Ok(Usage {
                    plan: Some("Max 5x".into()),
                    meters: vec![Meter::percent("5-hour", 42.0, None, None)],
                    notes: vec![],
                }),
            },
            Report {
                id: ProviderId::Copilot,
                outcome: Ok(Usage {
                    plan: None,
                    meters: vec![Meter::percent(
                        "Premium requests",
                        10.0,
                        Some("30 / 300".into()),
                        None,
                    )],
                    notes: vec![],
                }),
            },
            Report {
                id: ProviderId::Deepseek,
                outcome: Err(FetchError::Failed("boom".into())),
            },
        ];
        let refs: Vec<&Report> = reports.iter().collect();
        let out = text(
            &refs,
            Style {
                color: false,
                width: None,
            },
        );
        let bar_cols: Vec<_> = out.lines().filter_map(|l| l.find(['━', '─'])).collect();
        assert_eq!(bar_cols.len(), 2);
        assert_eq!(bar_cols[0], bar_cols[1]);
        // The plan ends where the percent column ends.
        let header = out.lines().find(|l| l.starts_with("  Claude")).unwrap();
        assert!(header.ends_with("Max 5x"));
        let meter = out.lines().find(|l| l.contains("42%")).unwrap();
        let pct_end = meter.chars().position(|c| c == '%').unwrap() + 1;
        assert_eq!(header.chars().count(), pct_end);
        assert!(out.contains("    ✗ boom\n"));
        assert!(!out.contains('\x1b'));
    }
}
