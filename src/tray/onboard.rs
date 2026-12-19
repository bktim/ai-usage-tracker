//! Setting a provider up from Providers ▸: a native dialog that says what is missing and
//! does the next step — opens Terminal on the provider's own sign-in command, links its
//! download page, or takes an API key into the Keychain.

use std::process::Command;

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSAlert, NSAlertStyle, NSApplication, NSSecureTextField, NSTextField};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

use crate::providers::{installed, ProviderId, Setup};

thread_local! {
    /// Set by `--tray-preview --setup-dialog`: the dialog is drawn into this PNG instead
    /// of being shown, and counts as cancelled.
    static SNAPSHOT: std::cell::RefCell<Option<(std::path::PathBuf, bool)>> =
        const { std::cell::RefCell::new(None) };
}

/// Draws the setup dialog for `id` into a PNG.
pub fn snapshot(
    id: ProviderId,
    path: &std::path::Path,
    dark: bool,
    mtm: MainThreadMarker,
) -> Result<(), String> {
    SNAPSHOT.with(|s| *s.borrow_mut() = Some((path.to_path_buf(), dark)));
    run(id, "example reason", mtm);
    SNAPSHOT.with(|s| s.borrow_mut().take());
    if path.exists() {
        Ok(())
    } else {
        Err("the dialog could not be drawn".into())
    }
}

/// What the user chose in the setup dialog.
#[derive(Debug, PartialEq)]
pub enum Choice {
    /// Terminal was opened on the sign-in command: wait for the login to appear.
    SignedInElsewhere,
    /// The download page was opened: wait for install and sign-in.
    Installing,
    CheckAgain,
    /// An API key was saved to the Keychain: check it.
    KeySaved,
    Cancel,
}

const FIRST: isize = 1000; // NSAlertFirstButtonReturn
const SECOND: isize = 1001;

/// Shows the setup dialog for `id`, which reported `reason` (e.g. "Grok CLI is not
/// logged in"), and carries out the choice that needs doing at once.
pub fn run(id: ProviderId, reason: &str, mtm: MainThreadMarker) -> Choice {
    let name = id.short_name();
    let detail = format!("\n\nDetails: {}.", reason.trim_end_matches('.'));
    match id.setup() {
        Setup::SignIn {
            program,
            command,
            steps,
            ..
        } if installed(program) => {
            let text = format!(
                "{name} isn't signed in on this Mac yet.\n\nSign In opens Terminal and runs \
                 “{command}”. {steps}\n\naiu adds {name} by itself as soon as you're signed \
                 in.{detail}"
            );
            match alert(
                mtm,
                Some(id),
                &format!("Set up {name}"),
                &text,
                &["Sign In…", "Cancel"],
                None,
            ) {
                FIRST => match open_terminal(id, command) {
                    Ok(()) => Choice::SignedInElsewhere,
                    Err(e) => {
                        message(
                            mtm,
                            "Couldn't open Terminal",
                            &format!("{e}\n\nRun “{command}” yourself."),
                        );
                        Choice::Cancel
                    }
                },
                _ => Choice::Cancel,
            }
        }
        Setup::SignIn {
            program,
            command,
            install_url,
            ..
        } => {
            let get = install_url.map(|_| "Download…");
            let text = format!(
                "{name} needs its command-line tool, “{program}”, which isn't installed (or \
                 isn't on your PATH).\n\nInstall it, then sign in with “{command}”. aiu adds \
                 {name} by itself once that's done.{detail}"
            );
            let buttons: Vec<&str> = get.into_iter().chain(["Check Again", "Cancel"]).collect();
            let r = alert(
                mtm,
                Some(id),
                &format!("Set up {name}"),
                &text,
                &buttons,
                None,
            );
            match (install_url, r) {
                (Some(url), FIRST) => {
                    let _ = Command::new("/usr/bin/open").arg(url).status();
                    Choice::Installing
                }
                (Some(_), SECOND) | (None, FIRST) => Choice::CheckAgain,
                _ => Choice::Cancel,
            }
        }
        Setup::ApiKey {
            env,
            keys_url,
            keychain_service,
        } => loop {
            let field = NSSecureTextField::initWithFrame(
                NSSecureTextField::alloc(mtm),
                NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(300.0, 24.0)),
            );
            field.setPlaceholderString(Some(&NSString::from_str("sk-…")));
            let text = format!(
                "Paste a {name} API key. aiu keeps it in your macOS Keychain and sends it only \
                 to {name}'s own API.\n\n(Setting {env} in your shell profile works too.)"
            );
            let as_field: &NSTextField = &field;
            match alert(
                mtm,
                Some(id),
                &format!("Set up {name}"),
                &text,
                &["Save", "Get a Key…", "Cancel"],
                Some(as_field),
            ) {
                FIRST => {
                    let key = field.stringValue().to_string();
                    match save_key(keychain_service, key.trim()) {
                        Ok(()) => return Choice::KeySaved,
                        Err(e) => message(mtm, "Couldn't save the key", &e),
                    }
                }
                SECOND => {
                    let _ = Command::new("/usr/bin/open").arg(keys_url).status();
                }
                _ => return Choice::Cancel,
            }
        },
        Setup::App {
            app,
            steps,
            download_url,
        } => {
            let installed = app_installed(app);
            let (text, first) = if installed {
                (format!("{name} isn't signed in on this Mac yet.\n\n{steps}\n\naiu adds {name} by itself as soon as you're signed in.{detail}"), format!("Open {app}"))
            } else {
                (format!("{name} needs the {app} app, which isn't installed.\n\nInstall it and sign in; aiu adds {name} by itself once that's done.{detail}"), "Download…".to_string())
            };
            match alert(
                mtm,
                Some(id),
                &format!("Set up {name}"),
                &text,
                &[first.as_str(), "Cancel"],
                None,
            ) {
                FIRST if installed => {
                    let _ = Command::new("/usr/bin/open").args(["-a", app]).status();
                    Choice::SignedInElsewhere
                }
                FIRST => {
                    let _ = Command::new("/usr/bin/open").arg(download_url).status();
                    Choice::Installing
                }
                _ => Choice::Cancel,
            }
        }
    }
}

fn app_installed(app: &str) -> bool {
    let name = format!("{app}.app");
    std::path::Path::new("/Applications").join(&name).exists()
        || dirs::home_dir().is_some_and(|h| h.join("Applications").join(&name).exists())
}

/// A one-button notice.
pub fn message(mtm: MainThreadMarker, title: &str, text: &str) {
    alert(mtm, None, title, text, &["OK"], None);
}

fn alert(
    mtm: MainThreadMarker,
    icon: Option<ProviderId>,
    title: &str,
    text: &str,
    buttons: &[&str],
    field: Option<&NSTextField>,
) -> isize {
    // A menu-bar app is never frontmost by itself: bring the dialog to the front.
    #[allow(deprecated)]
    NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
    let alert: Retained<NSAlert> = NSAlert::new(mtm);
    alert.setAlertStyle(NSAlertStyle::Informational);
    if let Some(img) = icon.and_then(crate::tray::style::dialog_icon) {
        // SAFETY: a valid, retained NSImage; the alert keeps its own reference.
        unsafe { alert.setIcon(Some(&img)) };
    }
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(text));
    for b in buttons {
        alert.addButtonWithTitle(&NSString::from_str(b));
    }
    if let Some(f) = field {
        alert.setAccessoryView(Some(f));
        alert.window().setInitialFirstResponder(Some(f));
    }
    if let Some((path, dark)) = SNAPSHOT.with(|s| s.borrow().clone()) {
        alert.layout();
        crate::tray::preview::draw_window(&alert.window(), &path, dark);
        return 0; // no button: cancelled
    }
    alert.runModal()
}

/// Opens Terminal on a small script that runs `command` in your login shell (so it finds
/// the tool where your terminal does).
fn open_terminal(id: ProviderId, command: &str) -> Result<(), String> {
    let dir = crate::paths::cache_dir().ok_or("no cache directory")?;
    crate::paths::create_private_dir(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!(
        "sign-in-{}.command",
        id.short_name().to_lowercase()
    ));
    let script = format!(
        "#!/bin/sh\nclear\necho 'aiu: signing in to {name}. When you are done, aiu picks it up \
         by itself.'\necho\nexec \"${{SHELL:-/bin/zsh}}\" -lic '{command}'\n",
        name = id.short_name()
    );
    std::fs::write(&path, script).map_err(|e| e.to_string())?;
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
    }
    let status = Command::new("/usr/bin/open")
        .args(["-a", "Terminal"])
        .arg(&path)
        .status()
        .map_err(|e| e.to_string())?;
    status
        .success()
        .then_some(())
        .ok_or_else(|| format!("`open -a Terminal` failed ({status})"))
}

/// Stores an API key in the login keychain under `service` (account "aiu"). Written
/// in-process, so the item trusts aiu only — not `/usr/bin/security`, through which any
/// program could read it. An item from an older aiu (made with `security`) is replaced, so
/// it loses that wider access too.
fn save_key(service: &str, key: &str) -> Result<(), String> {
    if key.len() < 8
        || key.len() > 256
        || !key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    {
        return Err("That doesn't look like an API key (letters, digits, - _ . only).".into());
    }
    use security_framework::passwords::{delete_generic_password, set_generic_password};
    let _ = delete_generic_password(service, KEY_ACCOUNT);
    set_generic_password(service, KEY_ACCOUNT, key.as_bytes())
        .map_err(|e| format!("The Keychain refused it: {e}"))
}

/// The account aiu files the API keys pasted into it under.
pub const KEY_ACCOUNT: &str = "aiu";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_keys_that_could_break_the_command() {
        for bad in [
            "short",
            "has space here",
            "quote\"inside",
            "new\nline-xxxxxxxx",
        ] {
            assert!(save_key("aiu: test", bad).is_err(), "{bad}");
        }
    }
}
