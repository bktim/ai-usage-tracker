mod cmd;
mod config;
mod http;
mod live;
mod lockout;
mod model;
mod out;
mod pace;
mod paths;
mod providers;
mod render;
mod snapshot;
mod summary;
#[cfg(target_os = "macos")]
mod tray;
mod uninstall;

use std::io::IsTerminal;
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

use clap::Parser;

use model::FetchError;
use providers::ProviderId;
use render::{Report, Style};

/// Show how much of your AI subscription limits you have used.
///
/// Providers without credentials on this machine are skipped silently;
/// pass --all to list them along with setup instructions.
///
/// To never query a provider, list it in ~/.config/aiu/config.toml:
///   disabled = ["deepseek", "copilot"]
/// or set AIU_DISABLE=deepseek,copilot.
#[derive(Parser)]
#[command(name = "aiu", version)]
struct Cli {
    /// Only query these providers (comma-separated or repeated); overrides disabled ones
    #[arg(short, long, value_enum, value_delimiter = ',')]
    provider: Vec<ProviderId>,

    /// Skip these providers (comma-separated or repeated)
    #[arg(
        short = 'x',
        long,
        value_enum,
        value_delimiter = ',',
        value_name = "PROVIDER"
    )]
    exclude: Vec<ProviderId>,

    /// Also list providers that are not configured, with setup hints
    #[arg(short, long)]
    all: bool,

    /// Print machine-readable JSON instead of the table
    #[arg(long)]
    json: bool,

    /// When to use colors (auto honours NO_COLOR, CLICOLOR_FORCE and whether stdout is a terminal)
    #[arg(long, value_enum, default_value_t = ColorMode::Auto, value_name = "WHEN")]
    color: ColorMode,

    /// Same as --color=never
    #[arg(long, hide = true)]
    no_color: bool,

    /// Network timeout per provider, in seconds
    #[arg(long, default_value_t = 10, value_name = "SECS",
          value_parser = clap::value_parser!(u64).range(1..=120))]
    timeout: u64,

    /// Print a one-line summary for status bars (served from a cache, refreshed in the background)
    #[arg(long, conflicts_with_all = ["json", "all"])]
    line: bool,

    /// Remove everything aiu created (Open at Login, saved API keys, cache, logs, config)
    #[arg(long, exclusive = true)]
    uninstall: bool,

    /// Internal: fetch and update the --line cache
    #[arg(long, hide = true)]
    refresh_line: bool,

    /// Run as a macOS menu-bar app that refreshes in the background
    #[cfg(target_os = "macos")]
    #[arg(long, conflicts_with_all = ["json", "all"])]
    tray: bool,

    /// Accepted elsewhere only to explain that the menu-bar app needs macOS.
    #[cfg(not(target_os = "macos"))]
    #[arg(long, hide = true)]
    tray: bool,

    /// Keep the table on screen and up to date (refreshes every 2 minutes; Ctrl-C quits)
    #[arg(short, long, conflicts_with_all = ["json", "line"])]
    watch: bool,

    /// Internal: draw the menu-bar app's menu into a PNG
    #[cfg(target_os = "macos")]
    #[arg(long, hide = true, value_name = "PNG")]
    tray_preview: Option<std::path::PathBuf>,

    /// Internal: with --tray-preview, use sample data instead of your accounts
    #[cfg(target_os = "macos")]
    #[arg(long, hide = true, requires = "tray_preview")]
    demo: bool,

    /// Internal: with --tray-preview, draw this provider's setup dialog instead of the menu
    #[cfg(target_os = "macos")]
    #[arg(long, hide = true, requires = "tray_preview", value_name = "PROVIDER")]
    setup_dialog: Option<ProviderId>,

    /// Internal: with --tray-preview, draw in dark mode
    #[cfg(target_os = "macos")]
    #[arg(long, hide = true, requires = "tray_preview")]
    dark: bool,

    /// Internal: with --tray, first load PATH and exports from the login shell (used when
    /// started from Finder or at login, outside any terminal)
    #[cfg(target_os = "macos")]
    #[arg(long, hide = true, requires = "tray")]
    shell_env: bool,

    /// Internal: print the environment between two markers, for --shell-env
    #[cfg(target_os = "macos")]
    #[arg(long, hide = true, value_name = "MARKER", exclusive = true)]
    print_env: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum ColorMode {
    Auto,
    Always,
    Never,
}

impl ColorMode {
    fn enabled(self) -> bool {
        let env_set = |name| std::env::var_os(name).is_some_and(|v| !v.is_empty() && v != "0");
        match self {
            ColorMode::Always => true,
            ColorMode::Never => false,
            ColorMode::Auto if env_set("NO_COLOR") => false,
            ColorMode::Auto => env_set("CLICOLOR_FORCE") || std::io::stdout().is_terminal(),
        }
    }
}

/// Held by tests that change environment variables, so they don't race each other.
#[cfg(test)]
pub static TEST_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

const EXIT_NOTHING_CONFIGURED: u8 = 1;
const EXIT_PROVIDER_FAILED: u8 = 2;
/// The output couldn't be written, e.g. to a full disk; takes precedence over the others.
const EXIT_OUTPUT_FAILED: u8 = 3;
/// A feature this platform doesn't have; the same status clap gives for a usage error.
#[cfg(not(target_os = "macos"))]
const EXIT_UNSUPPORTED: u8 = 2;

/// What `aiu --tray` says outside macOS: what is missing, and what to use instead.
#[cfg(not(target_os = "macos"))]
const TRAY_UNAVAILABLE: &str = "aiu: the menu-bar app (--tray) is only available on macOS.\n\n\
On this system, use `aiu --watch` to keep the table on screen, or `aiu --line` for a\n\
one-line summary in a status bar (Waybar, i3blocks, Polybar, tmux). See the README's\n\
\"Status-bar line\" section.";

fn main() -> ExitCode {
    let status = run();
    if out::failed() {
        ExitCode::from(EXIT_OUTPUT_FAILED)
    } else {
        status
    }
}

fn run() -> ExitCode {
    let cli = Cli::parse_from(launch_args(std::env::args_os().collect()));

    if cli.uninstall {
        return if uninstall::run() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    #[cfg(target_os = "macos")]
    if let Some(marker) = &cli.print_env {
        tray::shell_env::print(marker);
        return ExitCode::SUCCESS;
    }
    #[cfg(target_os = "macos")]
    if cli.shell_env {
        // Before anything else runs: this sets environment variables, which is only sound
        // while the process is single-threaded.
        if let Err(e) = tray::shell_env::import() {
            tray::log::error(format!("using the launch environment: {e}"));
        }
    }

    #[cfg(not(target_os = "macos"))]
    if cli.tray {
        out::errln!("{TRAY_UNAVAILABLE}");
        return ExitCode::from(EXIT_UNSUPPORTED);
    }

    let selected: Vec<ProviderId> = if cli.provider.is_empty() {
        let mut disabled = config::disabled_providers(&mut |w| out::errln!("aiu: warning: {w}"));
        disabled.extend(&cli.exclude);
        ProviderId::ALL
            .into_iter()
            .filter(|p| !disabled.contains(p))
            .collect()
    } else {
        ProviderId::ALL
            .into_iter()
            .filter(|p| cli.provider.contains(p) && !cli.exclude.contains(p))
            .collect()
    };

    let timeout = Duration::from_secs(cli.timeout);

    // The menu-bar app opens even with every provider off, so they can be turned back on
    // from its menu; the preview shows that state too.
    #[cfg(target_os = "macos")]
    if let Some(path) = &cli.tray_preview {
        if let Some(id) = cli.setup_dialog {
            return match tray::preview::setup_dialog(path, id, cli.dark) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    out::errln!("aiu: {e}");
                    ExitCode::FAILURE
                }
            };
        }
        let (enabled, reports) = if cli.demo {
            tray::preview::demo_reports()
        } else {
            let reports = fetch_all(&selected, &providers::Ctx::new(timeout));
            (selected.clone(), reports)
        };
        return match tray::preview::render(path, &enabled, &reports, cli.dark) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                out::errln!("aiu: {e}");
                ExitCode::FAILURE
            }
        };
    }

    #[cfg(target_os = "macos")]
    if cli.tray {
        tray::run(selected, timeout);
    }

    if cli.refresh_line {
        let reports = fetch_all(&selected, &providers::Ctx::new(timeout));
        let reports = snapshot::fill_in_failures(reports, chrono::Utc::now(), summary::STALE_MAX);
        let line = summary::line(&reports);
        summary::store(&selected, &line);
        return ExitCode::SUCCESS;
    }
    if cli.line {
        // Numbers the menu-bar app (or any other run) fetched recently: no requests at all.
        let now = chrono::Utc::now();
        if let Some((reports, checked)) = snapshot::load(&selected, now) {
            if (now - checked)
                .to_std()
                .is_ok_and(|age| age < summary::MAX_AGE)
            {
                let reports = snapshot::fill_in_failures(reports, now, summary::STALE_MAX);
                out::outln!("{}", summary::line(&reports));
                return ExitCode::SUCCESS;
            }
        }
        // Always exit 0 with whatever we have: status bars hide output on failure.
        let args: Vec<String> = std::env::args().skip(1).filter(|a| a != "--line").collect();
        out::outln!("{}", summary::cached_line(&selected, &args));
        return ExitCode::SUCCESS;
    }

    if selected.is_empty() {
        out::errln!("aiu: every provider is disabled or excluded — nothing to show.");
        return ExitCode::from(EXIT_NOTHING_CONFIGURED);
    }

    // Explicitly requested providers are always shown, configured or not.
    let show_unconfigured = cli.all || !cli.provider.is_empty();
    let color = !cli.no_color && cli.color.enabled();
    let style = Style {
        color,
        width: terminal_width(),
    };
    if cli.watch {
        live::watch(&selected, timeout, color, show_unconfigured);
        return ExitCode::SUCCESS;
    }

    // In a terminal: draw the last known numbers at once, then update them in place as
    // live answers arrive. Piped or as JSON: wait for live answers only.
    let (reports, any_failed) = if !cli.json && std::io::stdout().is_terminal() {
        live::show(&selected, timeout, style, show_unconfigured)
    } else {
        let reports = fetch_all(&selected, &providers::Ctx::new(timeout));
        let any_failed = reports
            .iter()
            .any(|r| matches!(r.outcome, Err(FetchError::Failed(_))));
        let now = chrono::Utc::now();
        if cli.json {
            // Failures stay failures; their last good numbers come alongside.
            let last_good = snapshot::last_good(&reports, now, snapshot::LAST_GOOD_FOR);
            out::outln!(
                "{}",
                render::json(&visible(&reports, show_unconfigured), &last_good)
            );
        } else {
            let shown = snapshot::fill_in_failures(reports.clone(), now, snapshot::LAST_GOOD_FOR);
            let shown = visible(&shown, show_unconfigured);
            if !shown.is_empty() {
                out::print(format_args!("\n{}\n", render::text(&shown, style)));
            }
        }
        (reports, any_failed)
    };

    let any_configured = reports
        .iter()
        .any(|r| !matches!(r.outcome, Err(FetchError::NotConfigured(_))));
    if !any_configured && !show_unconfigured {
        out::errln!("No AI providers are configured. Set up at least one:\n");
        for id in &selected {
            out::errln!("  {:<16} {}", id.display_name(), id.setup_hint());
        }
        out::errln!("\nRun `aiu --all` for details.");
    }

    if !any_configured {
        ExitCode::from(EXIT_NOTHING_CONFIGURED)
    } else if any_failed {
        ExitCode::from(EXIT_PROVIDER_FAILED)
    } else {
        ExitCode::SUCCESS
    }
}

/// The program's name inside the macOS app bundle (its `CFBundleExecutable`).
const APP_EXECUTABLE: &str = "AI Usage";

/// The arguments to run with. Started as the app (from Finder, the Dock or `open`), the
/// binary is called "AI Usage" and gets no arguments of ours — at most the `-psn_…` that
/// older macOS adds —, which means: the menu-bar app, with the login shell's environment.
/// As `aiu` (the CLI, also via Homebrew's link into the bundle) nothing changes.
fn launch_args(mut args: Vec<std::ffi::OsString>) -> Vec<std::ffi::OsString> {
    let as_app = args.first().is_some_and(|a| {
        std::path::Path::new(a).file_name() == Some(std::ffi::OsStr::new(APP_EXECUTABLE))
    });
    if !as_app || !cfg!(target_os = "macos") {
        return args;
    }
    args.retain(|a| !a.to_string_lossy().starts_with("-psn_"));
    if args.len() == 1 {
        args.extend(["--tray", "--shell-env"].map(std::ffi::OsString::from));
    }
    args
}

/// The reports to show: unconfigured providers only when asked for.
pub fn visible(reports: &[Report], show_unconfigured: bool) -> Vec<&Report> {
    reports
        .iter()
        .filter(|r| show_unconfigured || !matches!(r.outcome, Err(FetchError::NotConfigured(_))))
        .collect()
}

/// Width of the terminal stdout is connected to, if it is one.
fn terminal_width() -> Option<usize> {
    if !std::io::stdout().is_terminal() {
        return None;
    }
    live::terminal_size()
        .0
        .or_else(|| std::env::var("COLUMNS").ok()?.parse().ok())
}

/// Queries every selected provider in parallel, records the results for the next run, and
/// returns them in `selected` order.
pub fn fetch_all(selected: &[ProviderId], ctx: &providers::Ctx) -> Vec<Report> {
    let mut slots: Vec<Option<Report>> = selected.iter().map(|_| None).collect();
    fetch_each(selected, ctx, |i, r| slots[i] = Some(r));
    slots.into_iter().flatten().collect()
}

/// Queries every selected provider in parallel, calling `on_result` with each one's index
/// in `selected` as soon as it answers, then records all results for the next run.
pub fn fetch_each(
    selected: &[ProviderId],
    ctx: &providers::Ctx,
    mut on_result: impl FnMut(usize, Report),
) {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut done = Vec::with_capacity(selected.len());
    thread::scope(|scope| {
        for (i, &id) in selected.iter().enumerate() {
            let tx = tx.clone();
            scope.spawn(move || {
                let outcome =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| id.fetch(ctx)))
                        .unwrap_or_else(|_| {
                            Err(FetchError::Failed("internal error (panic)".into()))
                        });
                let _ = tx.send((i, Report { id, outcome }));
            });
        }
        drop(tx);
        for (i, report) in rx {
            done.push(report.clone());
            on_result(i, report);
        }
    });
    snapshot::save(&done, chrono::Utc::now());
}

#[cfg(test)]
mod tests {
    use super::launch_args;
    use std::ffi::OsString;

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn starting_the_app_runs_the_menu_bar_app() {
        let app = "/Applications/AI Usage.app/Contents/MacOS/AI Usage";
        if cfg!(target_os = "macos") {
            let want = args(&[app, "--tray", "--shell-env"]);
            assert_eq!(launch_args(args(&[app])), want);
            assert_eq!(launch_args(args(&[app, "-psn_0_12345"])), want);
        } else {
            // There is no app elsewhere: the name means nothing.
            assert_eq!(launch_args(args(&[app])), args(&[app]));
        }
        // Explicit arguments, and the CLI under its own name, are left alone.
        assert_eq!(
            launch_args(args(&[app, "--version"])),
            args(&[app, "--version"])
        );
        assert_eq!(launch_args(args(&["aiu"])), args(&["aiu"]));
        assert_eq!(
            launch_args(args(&["/opt/homebrew/bin/aiu", "--line"])),
            args(&["/opt/homebrew/bin/aiu", "--line"])
        );
    }
}
