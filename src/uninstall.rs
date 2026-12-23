//! `aiu --uninstall`: removes everything aiu itself put on this machine — never another
//! tool's login. The binary or app is left for its installer (Homebrew, cargo, the Trash).

use std::path::Path;

use crate::out::outln;

/// Removes aiu's files, Open at Login and the API keys pasted into the menu-bar app, and
/// reports each step. Returns whether everything went.
pub fn run() -> bool {
    let mut ok = true;
    let mut removed = 0;
    let mut step = |what: String, result: std::io::Result<bool>| match result {
        Ok(true) => {
            removed += 1;
            outln!("  removed  {what}");
        }
        Ok(false) => {}
        Err(e) => {
            ok = false;
            outln!("  FAILED   {what}: {e}");
        }
    };
    outln!("Removing what aiu created:");

    #[cfg(target_os = "macos")]
    {
        // Stop the menu-bar app started at login, then take away its LaunchAgent.
        let label = crate::tray::login::LABEL;
        // SAFETY: getuid has no preconditions.
        let uid = unsafe { libc::getuid() };
        let _ = std::process::Command::new("/bin/launchctl")
            .args(["bootout", &format!("gui/{uid}/{label}")])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        if let Some(plist) = crate::tray::login::plist_path() {
            step(plist.display().to_string(), remove_file(&plist));
        }
        for service in [
            crate::providers::deepseek::KEYCHAIN_SERVICE,
            crate::providers::minimax::KEYCHAIN_SERVICE,
            crate::providers::moonshot::KEYCHAIN_SERVICE,
            crate::providers::openrouter::KEYCHAIN_SERVICE,
            crate::providers::siliconflow::KEYCHAIN_SERVICE,
        ] {
            step(format!("Keychain item \"{service}\""), remove_key(service));
        }
        if let Some(log) = crate::tray::log::path() {
            step(log.display().to_string(), remove_file(&log));
            step(
                log.with_extension("log.old").display().to_string(),
                remove_file(&log.with_extension("log.old")),
            );
        }
    }

    if let Some(dir) = crate::paths::cache_dir() {
        step(dir.display().to_string(), remove_dir(&dir));
    }
    if let Some(config) = crate::config::path() {
        step(config.display().to_string(), remove_file(&config));
        // The `aiu` directory, if that leaves it empty; never anything else.
        if let Some(dir) = config.parent().filter(|d| d.ends_with("aiu")) {
            let _ = std::fs::remove_dir(dir);
        }
    }

    if removed == 0 && ok {
        outln!("  nothing to remove");
    }
    outln!(
        "\nThe logins of Claude Code, Codex, gh and the other tools were not touched.\n\
         To remove aiu itself: `brew uninstall aiu` (or `brew uninstall --cask ai-usage`), \
         `cargo uninstall ai-usage`, or move \"AI Usage.app\" to the Trash."
    );
    ok
}

/// `Ok(false)` if there was nothing to remove.
fn remove_file(path: &Path) -> std::io::Result<bool> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn remove_dir(path: &Path) -> std::io::Result<bool> {
    match std::fs::remove_dir_all(path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

#[cfg(target_os = "macos")]
fn remove_key(service: &str) -> std::io::Result<bool> {
    use security_framework::passwords::delete_generic_password;
    /// errSecItemNotFound.
    const NOT_FOUND: i32 = -25300;
    let mut removed = false;
    // Keys saved by this version (account "aiu"), and by older ones through `security`.
    loop {
        match delete_generic_password(service, crate::tray::onboard::KEY_ACCOUNT) {
            Ok(()) => removed = true,
            Err(e) if e.code() == NOT_FOUND => break,
            Err(e) => return Err(std::io::Error::other(e.to_string())),
        }
    }
    Ok(removed)
}
