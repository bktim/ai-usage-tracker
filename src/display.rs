use crate::codex::CodexUsage;
use crate::copilot::CopilotUsage;

pub enum ProviderResult {
    Codex(CodexUsage),
    CodexUnavailable(String),
    CodexError(String),
    Copilot(CopilotUsage),
    CopilotUnavailable(String),
    CopilotError(String),
}

const BAR_WIDTH: usize = 20;

pub fn print_results(results: &[ProviderResult]) {
    println!();

    for (i, result) in results.iter().enumerate() {
        if i > 0 {
            println!();
        }
        match result {
            ProviderResult::Codex(usage) => print_codex(usage),
            ProviderResult::CodexUnavailable(msg) => {
                print_header("ChatGPT / Codex");
                print_dim(&format!("    {msg}"));
            }
            ProviderResult::CodexError(msg) => {
                print_header("ChatGPT / Codex");
                print_error(&format!("    error: {msg}"));
            }
            ProviderResult::Copilot(usage) => print_copilot(usage),
            ProviderResult::CopilotUnavailable(msg) => {
                print_header("GitHub Copilot");
                print_dim(&format!("    {msg}"));
            }
            ProviderResult::CopilotError(msg) => {
                print_header("GitHub Copilot");
                print_error(&format!("    error: {msg}"));
            }
        }
    }

    println!();
}

fn print_codex(usage: &CodexUsage) {
    let plan_label = match usage.plan.as_str() {
        "plus" => "Plus",
        "pro" => "Pro",
        "team" => "Team",
        "enterprise" => "Enterprise",
        other => other,
    };
    print_header(&format!("ChatGPT / Codex  ({plan_label})"));

    if let Some(ref w) = usage.primary {
        print_window(w);
    }
    if let Some(ref w) = usage.secondary {
        print_window(w);
    }
    if usage.primary.is_none() && usage.secondary.is_none() {
        print_dim("    no rate limit data");
    }
}

fn print_window(w: &crate::codex::RateWindow) {
    let pct = w.used_percent;
    let window_label = format_duration(w.window_seconds);
    let reset_label = format_duration(w.reset_seconds);

    let bar = progress_bar(pct / 100.0);
    let pct_str = format!("{pct:.0}%");

    println!(
        "    {:<10} {:<6}  {}  {}  resets in {}",
        w.label, window_label, bar, pct_str, reset_label
    );
}

fn print_copilot(usage: &CopilotUsage) {
    let plan_label = match usage.plan.as_str() {
        "individual" => "Individual",
        "business" => "Business",
        "enterprise" => "Enterprise",
        other => other,
    };
    print_header(&format!("GitHub Copilot  ({plan_label})"));

    let reset_str = usage
        .reset_date
        .as_deref()
        .map(|d| format!("resets {d}"))
        .unwrap_or_default();

    if usage.quotas.is_empty() {
        print_dim("    no quota data");
        return;
    }

    for q in &usage.quotas {
        if q.unlimited {
            continue;
        } else if q.entitlement > 0 {
            let used = q.entitlement - q.remaining;
            let fraction = (used as f64 / q.entitlement as f64).min(1.0);
            let bar = progress_bar(fraction);
            let pct = fraction * 100.0;
            println!(
                "    {:<14} {}  {:.0}%  {} / {}  {}",
                q.name, bar, pct, used, q.entitlement, reset_str
            );
        }
    }
}

fn progress_bar(fraction: f64) -> String {
    let filled = (fraction * BAR_WIDTH as f64).round() as usize;
    let filled = filled.min(BAR_WIDTH);
    let empty = BAR_WIDTH - filled;

    let color = if fraction >= 0.9 {
        "\x1b[31m"
    } else if fraction >= 0.7 {
        "\x1b[33m"
    } else {
        "\x1b[32m"
    };
    let reset = "\x1b[0m";

    let filled_str = "█".repeat(filled);
    let empty_str = "░".repeat(empty);

    format!("{color}{filled_str}{empty_str}{reset}")
}

fn format_duration(seconds: u64) -> String {
    if seconds == 0 {
        return "now".into();
    }
    let days = seconds / 86400;
    let hours = (seconds % 86400) / 3600;
    let minutes = (seconds % 3600) / 60;

    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else {
        format!("{minutes}m")
    }
}

fn print_header(title: &str) {
    println!("  \x1b[1m{title}\x1b[0m");
}

fn print_dim(msg: &str) {
    println!("\x1b[2m{msg}\x1b[0m");
}

fn print_error(msg: &str) {
    println!("\x1b[31m{msg}\x1b[0m");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip_ansi(s: &str) -> String {
        let mut out = String::new();
        let mut chars = s.chars();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                for c in chars.by_ref() {
                    if c == 'm' {
                        break;
                    }
                }
            } else {
                out.push(c);
            }
        }
        out
    }

    #[test]
    fn progress_bar_has_fixed_width() {
        for fraction in [0.0, 0.08, 0.5, 0.7, 1.0, 1.5, -0.2] {
            let bar = strip_ansi(&progress_bar(fraction));
            assert_eq!(bar.chars().count(), BAR_WIDTH, "fraction {fraction}");
        }
    }

    #[test]
    fn progress_bar_fills_proportionally() {
        let bar = strip_ansi(&progress_bar(0.5));
        assert_eq!(bar.chars().filter(|&c| c == '█').count(), BAR_WIDTH / 2);
        assert_eq!(strip_ansi(&progress_bar(0.0)), "░".repeat(BAR_WIDTH));
        assert_eq!(strip_ansi(&progress_bar(2.0)), "█".repeat(BAR_WIDTH));
    }

    #[test]
    fn progress_bar_colour_reflects_usage() {
        assert!(progress_bar(0.1).starts_with("\x1b[32m"));
        assert!(progress_bar(0.7).starts_with("\x1b[33m"));
        assert!(progress_bar(0.95).starts_with("\x1b[31m"));
    }

    #[test]
    fn format_duration_picks_largest_units() {
        assert_eq!(format_duration(0), "now");
        assert_eq!(format_duration(34 * 60), "34m");
        assert_eq!(format_duration(2 * 3600 + 5 * 60), "2h 5m");
        assert_eq!(format_duration(86400 + 21 * 3600 + 59), "1d 21h");
    }
}
