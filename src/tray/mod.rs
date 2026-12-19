//! macOS menu-bar mode: one bar per provider in the icon, a compact table in the menu.

use std::collections::HashMap;
use std::fs::File;
use std::process;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use chrono::{DateTime, Local, Timelike};
use clap::ValueEnum;
use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
use tray_icon::menu::{
    CheckMenuItem, ContextMenu, IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu,
};
use tray_icon::{TrayIcon, TrayIconBuilder};

use crate::model::{FetchError, Usage};
use crate::providers::{Ctx, ProviderId};
use crate::render::Report;

mod icon;
pub mod log;
pub(crate) mod login;
mod menu;
pub(crate) mod onboard;
pub mod preview;
pub mod shell_env;
pub(crate) mod style;

use icon::{bar_for, bars_icon, Bar};
use menu::{Entry, Item, Stale, State, ID_LOGIN, ID_QUIT, ID_REFRESH, ID_TOGGLE};

/// How often to refresh, by the wall clock: after the Mac sleeps, a refresh is due at once.
const REFRESH_EVERY: Duration = Duration::from_secs(5 * 60);
/// Retry sooner when nothing loaded (e.g. just woken up, Wi-Fi not back yet).
const RETRY_EVERY: Duration = Duration::from_secs(60);
/// Pointing at or clicking the icon refreshes data older than this, so the menu is current
/// when you look without polling often while you don't.
const FRESH_ON_LOOK: chrono::TimeDelta = chrono::TimeDelta::seconds(60);
/// How long a provider that answered HTTP 429 is left alone by timed refreshes.
const RATE_LIMIT_PAUSE: Duration = Duration::from_secs(15 * 60);
/// How long a provider whose login was rejected or has expired is left alone, unless its
/// login changes (a new sign-in) sooner. Without this, a lapsed login would be retried
/// every minute, around the clock.
const LOGIN_PAUSE: Duration = Duration::from_secs(15 * 60);

/// A provider timed refreshes leave alone for now.
struct Pause {
    until: SystemTime,
    /// For a rejected login: the login it was ([`ProviderId::account_key`]). A different
    /// one ends the pause at once.
    login: Option<String>,
}
/// How often the fetcher looks at the clock. Monotonic timers stop while the Mac sleeps,
/// so a short tick is what notices that a refresh is overdue after waking.
const TICK: Duration = Duration::from_secs(20);

/// Asks the fetcher to refresh at once, with this selection.
struct RefreshRequest {
    selection: Vec<ProviderId>,
    /// The user chose Refresh: providers paused after a 429 are asked too. Automatic
    /// refreshes (pointing at the icon, a reset passing, a new selection) respect the pause.
    manual: bool,
}

enum UserEvent {
    Menu(MenuEvent),
    /// The pointer entered the icon, or it was clicked.
    Look,
    /// Results of one refresh; providers not refreshed (paused after a 429) are absent.
    Reports(Vec<Report>),
    /// The result of checking one provider after a click in Providers ▸ (`watched`: it
    /// came from waiting for a sign-in to finish).
    Checked {
        report: Report,
        watched: bool,
    },
    /// Waiting for a sign-in gave up.
    WatchEnded(ProviderId),
}

/// How long aiu waits for a sign-in started from the setup dialog, and how often it looks.
const WATCH_FOR: Duration = Duration::from_secs(15 * 60);
const WATCH_EVERY: Duration = Duration::from_secs(3);

struct LiveMenu {
    menu: Menu,
    slots: Vec<menu::Slot>,
}

/// Abstracts the tray icon and its menu so redraw logic (including live updates while the
/// menu stays open) can be tested without a live AppKit session.
trait TraySurface {
    fn set_tray(&mut self, bars: &[Bar], title: Option<&str>, tooltip: &str);
    fn menu_is_open(&self) -> bool;
    fn replace_menu(&mut self, entries: &[Entry]);
    fn update_open_menu(&mut self, entries: &[Entry]);
}

struct RealTray {
    tray: TrayIcon,
    menu: Option<LiveMenu>,
}

impl TraySurface for RealTray {
    fn set_tray(&mut self, bars: &[Bar], title: Option<&str>, tooltip: &str) {
        let _ = self.tray.set_icon(Some(bars_icon(bars)));
        self.tray.set_title(title);
        let _ = self.tray.set_tooltip(Some(tooltip));
    }

    fn menu_is_open(&self) -> bool {
        menu_is_open()
    }

    fn replace_menu(&mut self, entries: &[Entry]) {
        let menu = Menu::new();
        let mut styling = Vec::new();
        let mut keep_alive = Vec::new();
        let looks = append_all(
            entries,
            &mut |i| menu.append(i).is_ok(),
            &mut styling,
            &mut keep_alive,
        );
        styling.push((menu.ns_menu(), looks));
        self.tray.set_menu(Some(Box::new(menu.clone())));
        // Style after attaching: the NSMenu items now exist and stay put.
        for (ns_menu, looks) in &styling {
            style::apply(*ns_menu, looks);
        }
        self.menu = Some(LiveMenu {
            menu,
            slots: menu::slots(entries),
        });
    }

    fn update_open_menu(&mut self, entries: &[Entry]) {
        let Some(live) = &self.menu else {
            return;
        };
        let updates = menu::plan_live_updates(&live.slots, entries);
        let ns_menu = live.menu.ns_menu();
        for (idx, update) in &updates {
            style::update_item(ns_menu, *idx, update);
        }
        style::finish_live_update(ns_menu);
    }
}

struct App {
    surface: RealTray,
    enabled: Vec<ProviderId>,
    data: Data,
    /// Asks the fetcher to refresh now.
    refresh: mpsc::Sender<RefreshRequest>,
    /// Last refresh started by pointing at the icon: at most one per [`FRESH_ON_LOOK`],
    /// even while providers keep failing.
    looked: Option<Instant>,
    timeout: Duration,
    proxy: EventLoopProxy<UserEvent>,
    /// Providers being checked after a click.
    checking: Vec<ProviderId>,
    /// Sign-ins being waited for, each with a flag that stops its watcher.
    waiting: Vec<(ProviderId, Arc<AtomicBool>)>,
    /// A clean menu rebuild is waiting for the open one to close: while open, existing
    /// items update in place so macOS keeps showing the menu instead of dismissing it.
    menu_pending: bool,
}

/// Whether a menu is open right now (macOS tracks open menus in this run-loop mode).
fn menu_is_open() -> bool {
    let mode = objc2_foundation::NSRunLoop::currentRunLoop().currentMode();
    // SAFETY: an immutable AppKit string constant.
    let tracking = unsafe { objc2_app_kit::NSEventTrackingRunLoopMode };
    mode.is_some_and(|m| &*m == tracking)
}

/// What the app knows about each provider.
#[derive(Default)]
struct Data {
    /// Latest outcome per provider.
    latest: HashMap<ProviderId, Result<Usage, FetchError>>,
    /// Last successful data per provider, shown when a later refresh fails.
    last_good: HashMap<ProviderId, (Usage, DateTime<Local>)>,
    /// Last time any provider loaded.
    updated: Option<DateTime<Local>>,
    last_refresh_failed: bool,
    refreshing: bool,
}

pub fn run(enabled: Vec<ProviderId>, timeout: Duration) -> ! {
    log::install_panic_hook();
    // Held for the life of the process: a second `aiu --tray` would add a second icon.
    let _lock = match single_instance_lock() {
        Lock::Held(file) => Some(file),
        Lock::Taken => {
            eprintln!("aiu: the menu-bar app is already running");
            process::exit(0);
        }
        Lock::Unavailable(e) => {
            log::error(format!(
                "cannot create the single-instance lock ({e}); continuing"
            ));
            None
        }
    };
    match login::update_if_outdated() {
        Ok(true) => log::error("updated the Open at Login LaunchAgent for this version"),
        Ok(false) => {}
        Err(e) => log::error(format!("cannot update the Open at Login LaunchAgent: {e}")),
    }

    let mut event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    // No Dock icon, no app menu: this lives only in the menu bar.
    event_loop.set_activation_policy(ActivationPolicy::Accessory);

    let proxy = event_loop.create_proxy();
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e| {
        let _ = proxy.send_event(UserEvent::Menu(e));
    })));

    let proxy = event_loop.create_proxy();
    tray_icon::TrayIconEvent::set_event_handler(Some(move |e| {
        if matches!(
            e,
            tray_icon::TrayIconEvent::Enter { .. } | tray_icon::TrayIconEvent::Click { .. }
        ) {
            let _ = proxy.send_event(UserEvent::Look);
        }
    }));

    let (refresh_tx, refresh_rx) = mpsc::channel::<RefreshRequest>();
    let proxy = event_loop.create_proxy();
    let selection = enabled.clone();
    thread::spawn(move || {
        fetcher(selection, timeout, &refresh_rx, |reports| {
            proxy.send_event(UserEvent::Reports(reports)).is_ok()
        })
    });

    let app_proxy = event_loop.create_proxy();
    let mut app: Option<App> = None;
    let mut refresh_tx = Some(refresh_tx);
    let mut next_tick = next_minute();
    event_loop.run(move |event, _, control_flow| {
        // Wake at the next minute so countdowns and "updated" stay current.
        *control_flow = ControlFlow::WaitUntil(next_tick);
        match event {
            // The status item must be created once the app has finished launching.
            Event::NewEvents(StartCause::Init) => {
                let tray = TrayIconBuilder::new()
                    .with_icon(bars_icon(&[]))
                    .with_tooltip("AI usage")
                    .build()
                    .unwrap_or_else(|e| {
                        log::error(format!("cannot create menu-bar icon: {e}"));
                        process::exit(1);
                    });
                let mut a = App {
                    surface: RealTray { tray, menu: None },
                    enabled: enabled.clone(),
                    data: Data::from_last_run(&enabled),
                    refresh: refresh_tx.take().expect("init runs once"),
                    looked: None,
                    timeout,
                    proxy: app_proxy.clone(),
                    checking: Vec::new(),
                    waiting: Vec::new(),
                    menu_pending: false,
                };
                a.redraw();
                app = Some(a);
            }
            Event::NewEvents(StartCause::ResumeTimeReached { .. }) => {
                if Instant::now() >= next_tick {
                    next_tick = next_minute();
                    *control_flow = ControlFlow::WaitUntil(next_tick);
                    if let Some(a) = &mut app {
                        a.refresh_if_unlocked();
                        a.redraw();
                    }
                }
            }
            Event::UserEvent(UserEvent::Reports(reports)) => {
                if let Some(a) = &mut app {
                    for r in &reports {
                        if let Err(FetchError::Failed(m)) = &r.outcome {
                            log::error(format!("{}: {m}", r.id.short_name()));
                        }
                    }
                    a.data.absorb(reports, Local::now());
                    a.redraw();
                    let line = crate::summary::line(&a.data.line_reports(&a.enabled, Local::now()));
                    crate::summary::store(&a.enabled, &line);
                }
            }
            Event::UserEvent(UserEvent::Look) => {
                let Some(a) = &mut app else { return };
                let stale = a
                    .data
                    .updated
                    .is_none_or(|t| Local::now() - t > FRESH_ON_LOOK);
                let throttled = a
                    .looked
                    .is_some_and(|t| t.elapsed() < FRESH_ON_LOOK.to_std().unwrap_or_default());
                if stale && !throttled && !a.data.refreshing && !a.enabled.is_empty() {
                    a.looked = Some(Instant::now());
                    a.data.refreshing = true;
                    a.request_refresh(false);
                }
            }
            Event::UserEvent(UserEvent::Checked { report, watched }) => {
                if let Some(a) = &mut app {
                    a.checked(report, watched);
                }
            }
            Event::UserEvent(UserEvent::WatchEnded(id)) => {
                if let Some(a) = &mut app {
                    a.waiting.retain(|(p, _)| *p != id);
                    a.redraw();
                }
            }
            Event::UserEvent(UserEvent::Menu(e)) => {
                let Some(a) = &mut app else { return };
                match e.id.0.as_str() {
                    ID_QUIT => *control_flow = ControlFlow::Exit,
                    ID_REFRESH => {
                        a.data.refreshing = true;
                        a.redraw();
                        a.request_refresh(true);
                    }
                    ID_LOGIN => {
                        if let Err(e) = login::set_enabled(!login::is_enabled()) {
                            log::error(format!("cannot change Open at Login: {e}"));
                        }
                        a.redraw();
                    }
                    id => {
                        if let Some(p) = id.strip_prefix(ID_TOGGLE) {
                            if let Ok(p) = ProviderId::from_str(p, false) {
                                a.clicked(p);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        // Check back shortly for the open menu to close, then install a clean rebuild.
        if *control_flow != ControlFlow::Exit {
            if let Some(a) = app.as_mut().filter(|a| a.menu_pending) {
                if menu_is_open() {
                    let poll = Instant::now() + Duration::from_millis(250);
                    *control_flow = ControlFlow::WaitUntil(poll.min(next_tick));
                } else {
                    a.redraw();
                }
            }
        }
    })
}

fn next_minute() -> Instant {
    let secs_into_minute = Local::now().second() as u64;
    Instant::now() + Duration::from_secs(60 - secs_into_minute.min(59))
}

/// The background fetcher: refreshes on a wall-clock schedule, or at once when asked.
/// `send` delivers results; it returns false once the app has quit.
fn fetcher(
    mut selection: Vec<ProviderId>,
    timeout: Duration,
    requests: &mpsc::Receiver<RefreshRequest>,
    mut send: impl FnMut(Vec<Report>) -> bool,
) {
    // One client for the life of the app: keeps connections and TLS setup warm.
    let ctx = Ctx::new(timeout);
    let mut paused: HashMap<ProviderId, Pause> = HashMap::new();
    let mut due = SystemTime::now();
    // A refresh was asked for: `Some(manual)`.
    let mut asked: Option<bool> = None;
    loop {
        let now = SystemTime::now();
        if asked.is_some() || now >= due {
            let manual = asked.take() == Some(true);
            let ids = to_ask(&selection, &paused, now, manual, &|id| id.account_key());
            let reports = crate::fetch_all(&ids, &ctx);
            for r in &reports {
                let pause = match &r.outcome {
                    Err(FetchError::Failed(m)) if m.starts_with(crate::http::RATE_LIMITED) => {
                        Some(Pause {
                            until: SystemTime::now() + RATE_LIMIT_PAUSE,
                            login: None,
                        })
                    }
                    Err(FetchError::Failed(m)) if crate::http::is_login_failure(m) => Some(Pause {
                        until: SystemTime::now() + LOGIN_PAUSE,
                        login: Some(r.id.account_key()),
                    }),
                    _ => None,
                };
                match pause {
                    Some(p) => {
                        paused.insert(r.id, p);
                    }
                    None => {
                        paused.remove(&r.id);
                    }
                }
            }
            let nothing_loaded = reports.iter().any(|r| r.outcome.is_err())
                && !reports.iter().any(|r| r.outcome.is_ok());
            due = SystemTime::now()
                + if nothing_loaded {
                    RETRY_EVERY
                } else {
                    REFRESH_EVERY
                };
            if !send(reports) {
                return;
            }
        }
        match requests.recv_timeout(TICK) {
            Ok(first) => {
                let mut manual = first.manual;
                selection = first.selection;
                for r in requests.try_iter() {
                    manual |= r.manual;
                    selection = r.selection;
                }
                asked = Some(manual);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// The providers a refresh asks. Only the Refresh command asks those that recently said
/// "too many requests" or turned the login down; everything else waits for their pause
/// to end — or, for a turned-down login, for the login to change.
fn to_ask(
    selection: &[ProviderId],
    paused: &HashMap<ProviderId, Pause>,
    now: SystemTime,
    manual: bool,
    login_of: &dyn Fn(ProviderId) -> String,
) -> Vec<ProviderId> {
    selection
        .iter()
        .copied()
        .filter(|p| {
            manual
                || paused.get(p).is_none_or(|pause| {
                    now >= pause.until || pause.login.as_ref().is_some_and(|l| *l != login_of(*p))
                })
        })
        .collect()
}

enum Lock {
    Held(File),
    Taken,
    Unavailable(String),
}

/// An exclusive lock on a file in the cache dir.
fn single_instance_lock() -> Lock {
    let Some(dir) = crate::paths::cache_dir() else {
        return Lock::Unavailable("no cache directory".into());
    };
    let _ = crate::paths::create_private_dir(&dir);
    let path = dir.join("tray.lock");
    let file = match crate::paths::create_private(&path) {
        Ok(f) => f,
        Err(e) => return Lock::Unavailable(format!("{}: {e}", path.display())),
    };
    match file.try_lock() {
        Ok(()) => Lock::Held(file),
        Err(std::fs::TryLockError::WouldBlock) => Lock::Taken,
        Err(std::fs::TryLockError::Error(e)) => Lock::Unavailable(e.to_string()),
    }
}

impl Data {
    /// Takes in a refresh's results. A provider whose refresh failed keeps showing its last
    /// good data, marked as not current.
    /// Starts from the numbers the last run of any aiu saved, so the menu is filled the
    /// moment the app starts (at login, say) while the first refresh is still under way.
    fn from_last_run(enabled: &[ProviderId]) -> Self {
        let mut data = Data {
            refreshing: true,
            ..Data::default()
        };
        let now = chrono::Utc::now();
        if let Some((reports, checked)) = crate::snapshot::load(enabled, now) {
            let at = checked.with_timezone(&Local);
            let good = crate::snapshot::last_good(&reports, now, crate::snapshot::LAST_GOOD_FOR);
            for (id, (since, u)) in good {
                data.last_good.insert(id, (u, since.with_timezone(&Local)));
            }
            for r in reports {
                if let Ok(u) = &r.outcome {
                    data.last_good.insert(r.id, (u.clone(), at));
                    data.updated = Some(at);
                }
                data.latest.insert(r.id, r.outcome);
            }
        }
        data
    }

    fn absorb(&mut self, reports: Vec<Report>, now: DateTime<Local>) {
        self.refreshing = false;
        if reports.is_empty() {
            // Every provider was paused: nothing learned, nothing changed.
            return;
        }
        let mut any_ok = false;
        let mut any_failed = false;
        for r in reports {
            match &r.outcome {
                Ok(u) => {
                    any_ok = true;
                    self.last_good.insert(r.id, (u.clone(), now));
                }
                Err(FetchError::Failed(_)) => any_failed = true,
                Err(FetchError::NotConfigured(_)) => {
                    self.last_good.remove(&r.id);
                }
            }
            self.latest.insert(r.id, r.outcome);
        }
        if any_ok {
            self.updated = Some(now);
        }
        self.last_refresh_failed = any_failed && !any_ok;
    }

    /// What to show for each enabled provider, and which of those are stale.
    fn shown(&self, enabled: &[ProviderId]) -> (Vec<Report>, Vec<(ProviderId, Stale)>) {
        let mut reports = Vec::new();
        let mut stale = Vec::new();
        for &id in enabled {
            let outcome = match (self.latest.get(&id), self.last_good.get(&id)) {
                (None, _) => continue,
                (Some(Err(FetchError::Failed(m))), Some((usage, since))) => {
                    stale.push((
                        id,
                        Stale {
                            error: m.clone(),
                            since: *since,
                        },
                    ));
                    Ok(usage.clone())
                }
                (Some(outcome), _) => outcome.clone(),
            };
            reports.push(Report { id, outcome });
        }
        (reports, stale)
    }

    /// Reports for `--line`: briefly stale data stands in for a failure, so a blip of
    /// network trouble doesn't flash "✗"; older stale data shows as the failure it is.
    fn line_reports(&self, enabled: &[ProviderId], now: DateTime<Local>) -> Vec<Report> {
        let (mut reports, stale) = self.shown(enabled);
        for (id, st) in stale {
            if now - st.since > crate::summary::STALE_MAX {
                if let Some(r) = reports.iter_mut().find(|r| r.id == id) {
                    r.outcome = Err(FetchError::Failed(st.error));
                }
            }
        }
        reports
    }
}

impl App {
    /// A click on a provider in Providers ▸: a shown one is turned off; any other is
    /// checked first, and only turned on once it works (or opens setup if it isn't set up).
    fn clicked(&mut self, id: ProviderId) {
        let not_set_up = matches!(
            self.data.latest.get(&id),
            Some(Err(FetchError::NotConfigured(_)))
        );
        if self.checking.contains(&id) {
        } else if self.enabled.contains(&id)
            && !not_set_up
            && !self.waiting.iter().any(|(p, _)| *p == id)
        {
            self.set_enabled(id, false);
        } else {
            self.check(id);
        }
    }

    /// Checks one provider in the background; the answer comes back as `Checked`.
    fn check(&mut self, id: ProviderId) {
        self.stop_waiting(id);
        if !self.checking.contains(&id) {
            self.checking.push(id);
        }
        self.redraw();
        let (proxy, timeout) = (self.proxy.clone(), self.timeout);
        thread::spawn(move || {
            let outcome = id.fetch(&Ctx::new(timeout));
            let _ = proxy.send_event(UserEvent::Checked {
                report: Report { id, outcome },
                watched: false,
            });
        });
    }

    /// Waits for a sign-in finished outside aiu (in Terminal, after installing): looks every
    /// few seconds until the provider is set up, then reports it like a check.
    fn watch(&mut self, id: ProviderId) {
        self.stop_waiting(id);
        let stop = Arc::new(AtomicBool::new(false));
        self.waiting.push((id, stop.clone()));
        self.redraw();
        let (proxy, timeout) = (self.proxy.clone(), self.timeout);
        thread::spawn(move || {
            let ctx = Ctx::new(timeout);
            let until = Instant::now() + WATCH_FOR;
            while Instant::now() < until {
                thread::sleep(WATCH_EVERY);
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                let outcome = id.fetch(&ctx);
                if !matches!(outcome, Err(FetchError::NotConfigured(_))) {
                    let _ = proxy.send_event(UserEvent::Checked {
                        report: Report { id, outcome },
                        watched: true,
                    });
                    return;
                }
            }
            let _ = proxy.send_event(UserEvent::WatchEnded(id));
        });
    }

    fn stop_waiting(&mut self, id: ProviderId) {
        self.waiting.retain(|(p, stop)| {
            if *p == id {
                stop.store(true, Ordering::Relaxed);
            }
            *p != id
        });
    }

    /// The answer to a check: working providers are turned on; ones that aren't set up get
    /// the setup dialog; ones that are set up but failing are turned on (their card shows
    /// the error) and the error is shown once.
    fn checked(&mut self, report: Report, watched: bool) {
        let id = report.id;
        self.checking.retain(|p| *p != id);
        if watched {
            self.waiting.retain(|(p, _)| *p != id);
        }
        let now = Local::now();
        match &report.outcome {
            Err(FetchError::NotConfigured(reason)) => {
                let reason = reason.clone();
                self.data.latest.insert(id, report.outcome);
                self.redraw();
                if !watched {
                    self.set_up(id, &reason);
                }
            }
            outcome => {
                if let Ok(u) = outcome {
                    self.data.last_good.insert(id, (u.clone(), now));
                    self.data.updated = Some(now);
                }
                let failure = match outcome {
                    Err(FetchError::Failed(m)) => Some(m.clone()),
                    _ => None,
                };
                self.data.latest.insert(id, report.outcome);
                self.set_enabled(id, true);
                if let (Some(m), Some(mtm)) = (failure, objc2::MainThreadMarker::new()) {
                    onboard::message(
                        mtm,
                        &format!("{} is set up but couldn't load", id.short_name()),
                        &format!("{m}\n\nIt stays in the menu and aiu keeps trying."),
                    );
                }
            }
        }
    }

    /// Shows the setup dialog and follows up on the choice.
    fn set_up(&mut self, id: ProviderId, reason: &str) {
        let Some(mtm) = objc2::MainThreadMarker::new() else {
            return;
        };
        match onboard::run(id, reason, mtm) {
            onboard::Choice::SignedInElsewhere | onboard::Choice::Installing => self.watch(id),
            onboard::Choice::CheckAgain | onboard::Choice::KeySaved => self.check(id),
            onboard::Choice::Cancel => {}
        }
    }

    fn set_enabled(&mut self, id: ProviderId, on: bool) {
        if on && !self.enabled.contains(&id) {
            self.enabled.push(id);
        } else if !on {
            self.enabled.retain(|&p| p != id);
        }
        self.enabled = ProviderId::ALL
            .into_iter()
            .filter(|p| self.enabled.contains(p))
            .collect();
        let disabled: Vec<ProviderId> = ProviderId::ALL
            .into_iter()
            .filter(|p| !self.enabled.contains(p))
            .collect();
        if let Err(e) = crate::config::save_disabled(&disabled) {
            log::error(format!("cannot save config: {e}"));
        }
        self.redraw();
        // The fetcher's selection changes too; turning one off needs no new data.
        self.request_refresh(false);
    }

    /// When everything was used up and the first reset has passed, checks at once, so the
    /// countdown gives way to real numbers as soon as something works again.
    fn refresh_if_unlocked(&mut self) {
        let (reports, _) = self.data.shown(&self.enabled);
        let due = crate::lockout::lockout(&reports)
            .and_then(|l| l.until)
            .is_some_and(|t| t <= chrono::Utc::now());
        let throttled = self
            .looked
            .is_some_and(|t| t.elapsed() < FRESH_ON_LOOK.to_std().unwrap_or_default());
        if due && !throttled && !self.data.refreshing {
            self.looked = Some(Instant::now());
            self.data.refreshing = true;
            self.request_refresh(false);
        }
    }

    fn request_refresh(&self, manual: bool) {
        let _ = self.refresh.send(RefreshRequest {
            selection: self.enabled.clone(),
            manual,
        });
    }

    fn redraw(&mut self) {
        let waiting: Vec<ProviderId> = self.waiting.iter().map(|(p, _)| *p).collect();
        let view = ViewState {
            enabled: &self.enabled,
            data: &self.data,
            open_at_login: login::is_enabled(),
            checking: &self.checking,
            waiting: &waiting,
        };
        redraw_surface(
            &mut self.surface,
            &view,
            &mut self.menu_pending,
            Local::now(),
        );
    }
}

struct ViewState<'a> {
    enabled: &'a [ProviderId],
    data: &'a Data,
    open_at_login: bool,
    checking: &'a [ProviderId],
    waiting: &'a [ProviderId],
}

fn redraw_surface(
    surface: &mut impl TraySurface,
    view: &ViewState<'_>,
    menu_pending: &mut bool,
    now: DateTime<Local>,
) {
    let (reports, stale) = view.data.shown(view.enabled);
    let bars: Vec<Bar> = view
        .enabled
        .iter()
        .filter_map(|id| match reports.iter().find(|r| r.id == *id) {
            None => Some(Bar::NoData),
            Some(r) => match &r.outcome {
                Ok(u) => Some(bar_for(u)),
                Err(FetchError::Failed(_)) => Some(Bar::Failed),
                Err(FetchError::NotConfigured(_)) => None,
            },
        })
        .collect();
    // Hovering the icon says which bar is which: "Claude 42/23%  Codex 76/31%".
    let line = crate::summary::line(&reports);
    let tip = if line.is_empty() {
        "AI usage".into()
    } else {
        line
    };
    // Everything used up: a quiet countdown beside the icon until the first comes back.
    let utc = now.to_utc();
    let lockout = crate::lockout::lockout(&reports);
    let title = lockout
        .and_then(|l| l.until)
        .map(|t| crate::lockout::countdown(t, utc));
    let tip = match &lockout {
        Some(l) => format!("{}\n{tip}", crate::lockout::message(l, utc)),
        None => tip,
    };
    surface.set_tray(&bars, title.as_deref(), &tip);

    let not_set_up: Vec<ProviderId> = view
        .data
        .latest
        .iter()
        .filter(|(_, o)| matches!(o, Err(FetchError::NotConfigured(_))))
        .map(|(p, _)| *p)
        .collect();
    let state = State {
        enabled: view.enabled,
        reports: &reports,
        stale: &stale,
        updated: view.data.updated,
        last_refresh_failed: view.data.last_refresh_failed,
        refreshing: view.data.refreshing,
        open_at_login: view.open_at_login,
        checking: view.checking,
        waiting: view.waiting,
        not_set_up: &not_set_up,
    };
    let entries = menu::entries(&state, now);

    if surface.menu_is_open() {
        surface.update_open_menu(&entries);
        *menu_pending = true;
        return;
    }
    *menu_pending = false;
    surface.replace_menu(&entries);
}

/// Appends `entries` via `append`, returning each item's look in order. Submenus are built
/// recursively; their NSMenu and looks go into `styling`.
fn append_all<'e>(
    entries: &'e [Entry],
    append: &mut dyn FnMut(&dyn IsMenuItem) -> bool,
    styling: &mut Vec<(*mut std::ffi::c_void, Vec<Option<&'e menu::Look>>)>,
    keep_alive: &mut Vec<Submenu>,
) -> Vec<Option<&'e menu::Look>> {
    let mut looks = Vec::new();
    for entry in entries {
        match entry {
            Entry::Separator => {
                append(&PredefinedMenuItem::separator());
                looks.push(None);
            }
            Entry::Submenu { text, children } => {
                let sub = Submenu::new(text, true);
                let child_looks = append_all(
                    children,
                    &mut |i| sub.append(i).is_ok(),
                    styling,
                    keep_alive,
                );
                styling.push((sub.ns_menu(), child_looks));
                append(&sub);
                keep_alive.push(sub);
                looks.push(None);
            }
            Entry::Item(Item {
                id,
                text,
                enabled,
                checked,
                accelerator,
                look,
            }) => {
                let accel = accelerator.and_then(|a| a.parse().ok());
                let id = id.clone().unwrap_or_else(|| format!("row:{}", looks.len()));
                match checked {
                    Some(c) => append(&CheckMenuItem::with_id(id, text, *enabled, *c, accel)),
                    None => append(&MenuItem::with_id(id, text, *enabled, accel)),
                };
                looks.push(look.as_ref());
            }
        }
    }
    looks
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Meter;

    fn ok(id: ProviderId, pct: f64) -> Report {
        Report {
            id,
            outcome: Ok(Usage {
                meters: vec![Meter::percent("5-hour", pct, None, None)],
                ..Default::default()
            }),
        }
    }

    fn failed(id: ProviderId) -> Report {
        Report {
            id,
            outcome: Err(FetchError::Failed("could not connect (offline?)".into())),
        }
    }

    #[test]
    fn failed_refresh_keeps_last_good_data_marked_stale() {
        let ids = [ProviderId::Claude, ProviderId::Codex];
        let t0 = Local::now();
        let mut d = Data {
            refreshing: true,
            ..Data::default()
        };
        d.absorb(vec![ok(ids[0], 42.0), ok(ids[1], 10.0)], t0);
        assert_eq!(d.updated, Some(t0));
        assert!(!d.refreshing);

        let t1 = t0 + chrono::TimeDelta::minutes(5);
        d.absorb(vec![failed(ids[0]), failed(ids[1])], t1);
        // Nothing loaded: "updated" keeps the time of the data actually shown.
        assert_eq!(d.updated, Some(t0));
        assert!(d.last_refresh_failed);
        let (shown, stale) = d.shown(&ids);
        assert!(shown.iter().all(|r| r.outcome.is_ok()));
        assert_eq!(stale.len(), 2);
        assert_eq!(stale[0].1.since, t0);

        // `--line` uses stale data only while it is fresh enough.
        assert!(d.line_reports(&ids, t1).iter().all(|r| r.outcome.is_ok()));
        let later = t0 + chrono::TimeDelta::minutes(30);
        assert!(d
            .line_reports(&ids, later)
            .iter()
            .all(|r| r.outcome.is_err()));

        // One provider back: no longer "couldn't update".
        d.absorb(vec![ok(ids[0], 50.0)], t1);
        assert!(!d.last_refresh_failed);
        assert_eq!(d.shown(&ids).1.len(), 1);
    }

    #[test]
    fn providers_not_yet_loaded_are_left_out() {
        let d = Data::default();
        let (shown, stale) = d.shown(&[ProviderId::Claude]);
        assert!(shown.is_empty() && stale.is_empty());
    }

    #[test]
    fn only_the_refresh_command_asks_paused_providers() {
        let now = SystemTime::now();
        let sel = [ProviderId::Claude, ProviderId::Codex];
        let same = |_| "login-a".to_string();
        let paused = HashMap::from([(
            ProviderId::Codex,
            Pause {
                until: now + RATE_LIMIT_PAUSE,
                login: None,
            },
        )]);
        assert_eq!(
            to_ask(&sel, &paused, now, false, &same),
            [ProviderId::Claude]
        );
        assert_eq!(to_ask(&sel, &paused, now, true, &same), sel);
        assert_eq!(
            to_ask(&sel, &paused, now + RATE_LIMIT_PAUSE, false, &same),
            sel
        );
    }

    #[test]
    fn a_rejected_login_waits_until_it_changes_or_the_pause_ends() {
        let now = SystemTime::now();
        let sel = [ProviderId::Codex];
        let paused = HashMap::from([(
            ProviderId::Codex,
            Pause {
                until: now + LOGIN_PAUSE,
                login: Some("login-a".into()),
            },
        )]);
        let same = |_| "login-a".to_string();
        let changed = |_| "login-b".to_string();
        assert!(to_ask(&sel, &paused, now, false, &same).is_empty());
        assert_eq!(to_ask(&sel, &paused, now, false, &changed), sel);
        assert_eq!(to_ask(&sel, &paused, now + LOGIN_PAUSE, false, &same), sel);
        assert!(crate::http::is_login_failure(
            "authentication rejected (HTTP 401) — run `codex login`"
        ));
        assert!(crate::http::is_login_failure(
            "Grok login has expired and could not be renewed (x) — run `grok login`"
        ));
        assert!(!crate::http::is_login_failure(
            "could not connect (offline?)"
        ));
    }

    #[test]
    fn fetcher_refreshes_at_once_when_asked() {
        // Empty selections: exercises the loop without touching any real account.
        let (tx, rx) = mpsc::channel();
        tx.send(RefreshRequest {
            selection: vec![],
            manual: false,
        })
        .unwrap();
        let start = Instant::now();
        let mut calls = 0;
        fetcher(vec![], Duration::from_secs(1), &rx, |_| {
            calls += 1;
            calls < 2
        });
        assert_eq!(calls, 2);
        assert!(
            start.elapsed() < TICK,
            "the request did not wait for the timer"
        );
    }

    #[derive(Debug, Clone)]
    struct FakeMenuItem {
        slot: menu::Slot,
        entry: Entry,
        hidden: bool,
    }

    #[derive(Default)]
    struct FakeTray {
        bars: Vec<Bar>,
        title: Option<String>,
        tooltip: String,
        open: bool,
        replace_count: usize,
        items: Vec<FakeMenuItem>,
    }

    impl FakeTray {
        fn card(&self, id: ProviderId) -> &menu::Card {
            self.items
                .iter()
                .find_map(|item| match (&item.entry, item.hidden) {
                    (
                        Entry::Item(Item {
                            look: Some(menu::Look::Card(card)),
                            ..
                        }),
                        false,
                    ) if card.id == id => Some(card),
                    _ => None,
                })
                .expect("visible provider card")
        }

        fn item_in_slot(&self, slot: menu::Slot) -> Option<&FakeMenuItem> {
            self.items.iter().find(|item| item.slot == slot)
        }
    }

    impl TraySurface for FakeTray {
        fn set_tray(&mut self, bars: &[Bar], title: Option<&str>, tooltip: &str) {
            self.bars = bars.to_vec();
            self.title = title.map(str::to_string);
            self.tooltip = tooltip.to_string();
        }

        fn menu_is_open(&self) -> bool {
            self.open
        }

        fn replace_menu(&mut self, entries: &[Entry]) {
            self.replace_count += 1;
            let slots = menu::slots(entries);
            self.items = slots
                .into_iter()
                .zip(entries.iter().cloned())
                .map(|(slot, entry)| FakeMenuItem {
                    slot,
                    entry,
                    hidden: false,
                })
                .collect();
        }

        fn update_open_menu(&mut self, entries: &[Entry]) {
            let open_slots: Vec<menu::Slot> = self.items.iter().map(|i| i.slot).collect();
            for (idx, update) in menu::plan_live_updates(&open_slots, entries) {
                let item = &mut self.items[idx];
                match update {
                    menu::LiveItemUpdate::Hide => item.hidden = true,
                    menu::LiveItemUpdate::ShowSeparator => item.hidden = false,
                    menu::LiveItemUpdate::Card(card) => {
                        item.hidden = false;
                        if let Entry::Item(entry) = &mut item.entry {
                            entry.look = Some(menu::Look::Card(card.clone()));
                        }
                    }
                    menu::LiveItemUpdate::Text {
                        text,
                        enabled,
                        look,
                    } => {
                        item.hidden = false;
                        if let Entry::Item(entry) = &mut item.entry {
                            entry.text = text.to_string();
                            entry.enabled = enabled;
                            entry.look = look.cloned();
                        }
                    }
                }
            }
        }
    }

    fn report_with_reset(
        id: ProviderId,
        pct: f64,
        resets_at: chrono::DateTime<chrono::Utc>,
    ) -> Report {
        Report {
            id,
            outcome: Ok(Usage {
                meters: vec![Meter::percent("5-hour", pct, None, Some(resets_at))],
                ..Default::default()
            }),
        }
    }

    #[test]
    fn open_gui_refreshes_from_100_percent_red_to_0_percent_in_place() {
        let enabled = [ProviderId::Claude];
        let t0 = Local::now();
        let reset_at = t0.to_utc() + chrono::Duration::minutes(5);

        let mut data = Data::default();
        data.absorb(
            vec![report_with_reset(ProviderId::Claude, 100.0, reset_at)],
            t0,
        );

        let mut surface = FakeTray::default();
        let mut menu_pending = false;
        let draw =
            |surface: &mut FakeTray, data: &Data, menu_pending: &mut bool, now: DateTime<Local>| {
                let view = ViewState {
                    enabled: &enabled,
                    data,
                    open_at_login: false,
                    checking: &[],
                    waiting: &[],
                };
                redraw_surface(surface, &view, menu_pending, now);
            };

        // Initial render while closed: 100% red and lockout banner shown.
        draw(&mut surface, &data, &mut menu_pending, t0);
        assert_eq!(surface.replace_count, 1);
        assert_eq!(surface.bars, [Bar::Used(100.0)]);
        assert!(surface.title.is_some());
        assert!(surface.tooltip.contains("All limits reached"));
        assert!(!surface.item_in_slot(menu::Slot::Lockout).unwrap().hidden);
        assert!(
            !surface
                .item_in_slot(menu::Slot::LockoutSeparator)
                .unwrap()
                .hidden
        );
        let row_before = &surface.card(ProviderId::Claude).rows[0];
        assert_eq!(row_before.value, "100%");
        assert_eq!(
            style::row_severity(row_before),
            Some(crate::render::Severity::Critical)
        );
        assert_eq!(row_before.time[0].1, menu::Tone::Alert);

        // User opens the GUI and leaves it open across a refresh and limit reset.
        surface.open = true;
        data.refreshing = true;
        draw(&mut surface, &data, &mut menu_pending, t0);
        assert_eq!(surface.replace_count, 1);
        assert!(matches!(
            &surface.item_in_slot(menu::Slot::Refresh).unwrap().entry,
            Entry::Item(Item {
                text,
                enabled: false,
                look: None,
                ..
            }) if text == "Refreshing…"
        ));

        let t1 = t0 + chrono::TimeDelta::minutes(6);
        let next_reset = t1.to_utc() + chrono::Duration::hours(5);
        data.absorb(
            vec![report_with_reset(ProviderId::Claude, 0.0, next_reset)],
            t1,
        );
        draw(&mut surface, &data, &mut menu_pending, t1);

        // Tray icon updates AND the open GUI updates in the same redraw without replacing it.
        assert_eq!(surface.replace_count, 1);
        assert_eq!(surface.bars, [Bar::Used(0.0)]);
        assert_eq!(surface.title, None);
        assert!(!surface.tooltip.contains("All limits reached"));
        assert!(surface.item_in_slot(menu::Slot::Lockout).unwrap().hidden);
        assert!(
            surface
                .item_in_slot(menu::Slot::LockoutSeparator)
                .unwrap()
                .hidden
        );
        assert!(matches!(
            &surface.item_in_slot(menu::Slot::Refresh).unwrap().entry,
            Entry::Item(Item {
                text,
                enabled: true,
                look: Some(menu::Look::Suffixed { suffix, .. }),
                ..
            }) if text == "Refresh" && suffix.contains("updated")
        ));

        let row_after = &surface.card(ProviderId::Claude).rows[0];
        assert_eq!(row_after.value, "0%");
        assert_eq!(
            style::row_severity(row_after),
            Some(crate::render::Severity::Ok)
        );
        assert_eq!(row_after.bar.unwrap().0, 0.0);
        assert_eq!(row_after.time[0].1, menu::Tone::Secondary);
        assert!(row_after.tooltip.as_deref().unwrap().contains("0% used"));
        assert!(menu_pending);

        // Closing the GUI installs a clean rebuilt menu with no hidden lockout items.
        surface.open = false;
        draw(&mut surface, &data, &mut menu_pending, t1);
        assert_eq!(surface.replace_count, 2);
        assert!(!menu_pending);
        assert!(surface.item_in_slot(menu::Slot::Lockout).is_none());
        assert_eq!(surface.card(ProviderId::Claude).rows[0].value, "0%");
    }

    #[test]
    fn open_gui_refreshes_one_reset_provider_among_multiple_without_reopening() {
        let enabled = [ProviderId::Claude, ProviderId::Codex];
        let t0 = Local::now();
        let reset_at = t0.to_utc() + chrono::Duration::minutes(2);

        let mut data = Data::default();
        data.absorb(
            vec![
                report_with_reset(ProviderId::Claude, 100.0, reset_at),
                report_with_reset(ProviderId::Codex, 25.0, reset_at),
            ],
            t0,
        );

        let mut surface = FakeTray::default();
        let mut menu_pending = false;
        let view = ViewState {
            enabled: &enabled,
            data: &data,
            open_at_login: false,
            checking: &[],
            waiting: &[],
        };
        redraw_surface(&mut surface, &view, &mut menu_pending, t0);
        assert_eq!(surface.replace_count, 1);
        assert_eq!(surface.card(ProviderId::Claude).rows[0].value, "100%");
        assert_eq!(
            style::row_severity(&surface.card(ProviderId::Claude).rows[0]),
            Some(crate::render::Severity::Critical)
        );

        // Leave open; Claude resets to 0% while Codex stays at 25%.
        surface.open = true;
        let t1 = t0 + chrono::TimeDelta::minutes(3);
        let next_reset = t1.to_utc() + chrono::Duration::hours(5);
        data.absorb(
            vec![
                report_with_reset(ProviderId::Claude, 0.0, next_reset),
                report_with_reset(ProviderId::Codex, 25.0, next_reset),
            ],
            t1,
        );
        let view = ViewState {
            enabled: &enabled,
            data: &data,
            open_at_login: false,
            checking: &[],
            waiting: &[],
        };
        redraw_surface(&mut surface, &view, &mut menu_pending, t1);

        assert_eq!(surface.replace_count, 1);
        assert_eq!(surface.bars, [Bar::Used(0.0), Bar::Used(25.0)]);
        let claude_row = &surface.card(ProviderId::Claude).rows[0];
        assert_eq!(claude_row.value, "0%");
        assert_eq!(
            style::row_severity(claude_row),
            Some(crate::render::Severity::Ok)
        );
        assert_eq!(claude_row.time[0].1, menu::Tone::Secondary);
        assert_eq!(surface.card(ProviderId::Codex).rows[0].value, "25%");
    }
}
