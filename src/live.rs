//! `aiu` in a terminal: the table appears at once from the last known numbers, then each
//! provider's row is updated in place as its live answer arrives.

use std::io::Write;

use chrono::{DateTime, Utc};

use crate::model::FetchError;
use crate::providers::{Ctx, ProviderId};
use crate::render::{self, format_duration, Report, Style};
use crate::snapshot;

/// Numbers younger than this are shown without asking the providers again, so running
/// `aiu` repeatedly never hammers them.
const FRESH: chrono::TimeDelta = chrono::TimeDelta::seconds(60);

/// `aiu --watch`: how often the providers are asked again, and how often the screen
/// (countdowns, ages) is redrawn in between.
const WATCH_REFRESH: chrono::TimeDelta = chrono::TimeDelta::minutes(2);
const WATCH_REDRAW: std::time::Duration = std::time::Duration::from_secs(15);

/// Keeps the table on screen and current until interrupted, or until it can't be written any
/// more because the reader is gone or the disk is full. Numbers the menu-bar app (or
/// any other run) fetched recently are used as they are, so watching adds no requests
/// while the app runs.
pub fn watch(
    selected: &[ProviderId],
    timeout: std::time::Duration,
    color: bool,
    show_unconfigured: bool,
) {
    let ctx = Ctx::new(timeout);
    // This run's own latest results, in case the shared cache can't be written.
    let mut own: Option<(Vec<Report>, DateTime<Utc>)> = None;
    loop {
        let now = Utc::now();
        let style = Style {
            color,
            width: terminal_size().0,
        };
        let shared = snapshot::load(selected, now);
        let latest = match (shared, own.as_ref()) {
            (Some(s), Some(o)) if o.1 > s.1 => Some(o.clone()),
            (Some(s), _) => Some(s),
            (None, Some(o)) => Some(o.clone()),
            (None, None) => None,
        }
        .map(|(r, at)| {
            (
                snapshot::fill_in_failures(r, now, snapshot::LAST_GOOD_FOR),
                at,
            )
        });
        match latest {
            Some((reports, checked)) if now - checked < WATCH_REFRESH => {
                let footer = format!(
                    "  updated {} ago · next in {} · Ctrl-C to quit",
                    ago(now, checked),
                    ago(checked + WATCH_REFRESH, now)
                );
                if !full_screen(&frame(
                    &reports,
                    show_unconfigured,
                    style,
                    Some(&style_dim(style, &footer)),
                )) {
                    return;
                }
                std::thread::sleep(WATCH_REDRAW);
            }
            latest => {
                let footer = match &latest {
                    Some((_, checked)) => {
                        format!("  ⟳ refreshing…  numbers from {} ago", ago(now, *checked))
                    }
                    None => "  ⟳ loading…".into(),
                };
                let shown: Vec<Report> = latest.map(|(r, _)| r).unwrap_or_default();
                if !full_screen(&frame(
                    &shown,
                    show_unconfigured,
                    style,
                    Some(&style_dim(style, &footer)),
                )) {
                    return;
                }
                let reports = crate::fetch_all(selected, &ctx);
                own = Some((reports, Utc::now()));
            }
        }
    }
}

/// Clears the screen and draws `text` from the top: survives resizes and tall tables.
/// Returns whether there is any point in drawing again.
fn full_screen(text: &str) -> bool {
    crate::out::print(format_args!("\x1b[H\x1b[2J{text}"))
}

/// Shows the table and returns the final reports and whether any live query failed.
pub fn show(
    selected: &[ProviderId],
    timeout: std::time::Duration,
    style: Style,
    show_unconfigured: bool,
) -> (Vec<Report>, bool) {
    let now = Utc::now();
    let cached = snapshot::load(selected, now);

    if let Some((reports, checked)) = &cached {
        if now - *checked < FRESH {
            let footer = style_dim(style, &format!("  updated {} ago", ago(now, *checked)));
            // Judged before stale numbers stand in: a cached failure is still a failure.
            let failed = reports
                .iter()
                .any(|r| matches!(r.outcome, Err(FetchError::Failed(_))));
            let shown = snapshot::fill_in_failures(cached.unwrap().0, now, snapshot::LAST_GOOD_FOR);
            let mut screen = Screen::new(style);
            screen.draw(
                &frame(&shown, show_unconfigured, style, Some(&footer)),
                true,
            );
            return (shown, failed);
        }
    }

    let (cached, checked) = match cached {
        Some((r, c)) => (
            snapshot::fill_in_failures(r, now, snapshot::LAST_GOOD_FOR)
                .into_iter()
                .map(Some)
                .collect(),
            Some(c),
        ),
        None => (selected.iter().map(|_| None).collect::<Vec<_>>(), None),
    };
    let mut live: Vec<Option<Report>> = selected.iter().map(|_| None).collect();
    let mut screen = Screen::new(style);

    let draw = |screen: &mut Screen, live: &[Option<Report>]| {
        let shown: Vec<Report> = live
            .iter()
            .zip(&cached)
            .filter_map(|(l, c)| l.as_ref().or(c.as_ref()).cloned())
            .collect();
        let pending: Vec<&str> = selected
            .iter()
            .zip(live)
            .filter(|(_, l)| l.is_none())
            .map(|(id, _)| id.short_name())
            .collect();
        let mut footer = format!("  ⟳ refreshing {}…", pending.join(", "));
        if let Some(at) = checked {
            footer += &format!("  showing numbers from {} ago", ago(Utc::now(), at));
        }
        screen.draw(
            &frame(
                &shown,
                show_unconfigured,
                style,
                Some(&style_dim(style, &footer)),
            ),
            false,
        );
    };

    draw(&mut screen, &live);
    // Built only now: setting up TLS (system root certificates) costs tens of ms.
    let ctx = Ctx::new(timeout);
    crate::fetch_each(selected, &ctx, |i, r| {
        live[i] = Some(r);
        if live.iter().any(Option::is_none) {
            draw(&mut screen, &live);
        }
    });

    let reports: Vec<Report> = live.into_iter().flatten().collect();
    let failed = reports
        .iter()
        .any(|r| matches!(r.outcome, Err(FetchError::Failed(_))));
    let reports = snapshot::fill_in_failures(reports, Utc::now(), snapshot::LAST_GOOD_FOR);
    screen.draw(&frame(&reports, show_unconfigured, style, None), true);
    (reports, failed)
}

fn ago(now: DateTime<Utc>, at: DateTime<Utc>) -> String {
    let secs = (now - at).num_seconds().max(0);
    if secs < 60 {
        format!("{secs}s")
    } else {
        format_duration(secs as u64)
    }
}

fn style_dim(style: Style, text: &str) -> String {
    if style.color {
        format!("\x1b[2m{text}\x1b[0m")
    } else {
        text.to_string()
    }
}

/// The whole output: a blank line, the table, a blank line, and an optional footer.
fn frame(
    reports: &[Report],
    show_unconfigured: bool,
    style: Style,
    footer: Option<&str>,
) -> String {
    let visible = crate::visible(reports, show_unconfigured);
    let mut out = String::from("\n");
    if !visible.is_empty() {
        out += &render::text(&visible, style);
        out.push('\n');
    }
    if let Some(f) = footer {
        out += f;
        out.push('\n');
    }
    out
}

/// What has been printed so far, so it can be replaced.
struct Screen {
    lines: usize,
    cols: Option<usize>,
    rows: Option<usize>,
}

impl Screen {
    fn new(style: Style) -> Self {
        let (cols, rows) = terminal_size();
        Screen {
            lines: 0,
            cols: style.width.or(cols),
            rows,
        }
    }

    /// Replaces the previous frame with `text`. Frames taller than the terminal cannot be
    /// erased reliably, so they are drawn only when `last`; every frame that is erased
    /// later therefore fits.
    fn draw(&mut self, text: &str, last: bool) {
        let height = rows_used(text, self.cols);
        if !last && self.rows.is_some_and(|r| height >= r) {
            return;
        }
        let mut out = String::new();
        if self.lines > 0 {
            out += &format!("\x1b[{}F\x1b[J", self.lines);
        }
        out += text;
        let mut stdout = std::io::stdout().lock();
        let _ = stdout.write_all(out.as_bytes());
        let _ = stdout.flush();
        self.lines = height;
    }
}

/// Terminal rows `text` takes, counting lines that wrap.
fn rows_used(text: &str, cols: Option<usize>) -> usize {
    text.lines()
        .map(|l| {
            let w = visible_width(l);
            match cols {
                Some(c) if c > 0 && w > c => w.div_ceil(c),
                _ => 1,
            }
        })
        .sum()
}

/// Width without ANSI escape sequences.
fn visible_width(line: &str) -> usize {
    let mut n = 0;
    let mut in_escape = false;
    for c in line.chars() {
        match (in_escape, c) {
            (false, '\x1b') => in_escape = true,
            (true, c) if c.is_ascii_alphabetic() => in_escape = false,
            (true, _) => {}
            (false, _) => n += 1,
        }
    }
    n
}

/// Columns and rows of the terminal stdout is connected to.
pub fn terminal_size() -> (Option<usize>, Option<usize>) {
    #[cfg(unix)]
    {
        // SAFETY: TIOCGWINSZ fills a winsize struct for a terminal file descriptor.
        let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
        if unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut ws) } == 0
            && ws.ws_col > 0
        {
            return (Some(ws.ws_col as usize), Some(ws.ws_row as usize));
        }
    }
    (None, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_rows_without_escapes_and_with_wrapping() {
        assert_eq!(visible_width("\x1b[1mClaude\x1b[0m"), 6);
        assert_eq!(rows_used("a\nb\n", Some(80)), 2);
        assert_eq!(rows_used(&format!("{}\n", "x".repeat(170)), Some(80)), 3);
        assert_eq!(rows_used("\n", None), 1);
    }
}
