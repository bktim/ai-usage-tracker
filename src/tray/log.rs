//! The menu-bar app runs without a terminal, so its errors go to `~/Library/Logs/aiu.log`
//! (viewable in Console.app) as well as stderr. The log is rotated at 512 KiB.

use std::io::Write;
use std::path::PathBuf;

const MAX_LEN: u64 = 512 * 1024;

pub fn path() -> Option<PathBuf> {
    Some(dirs::home_dir()?.join("Library/Logs/aiu.log"))
}

/// Logs one message, with a timestamp. Failures to log are ignored.
pub fn error(msg: impl AsRef<str>) {
    let msg = msg.as_ref();
    eprintln!("aiu: {msg}");
    let Some(path) = path() else { return };
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_LEN) {
        let _ = std::fs::rename(&path, path.with_extension("log.old"));
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let line = format!(
        "{} [{}] {msg}\n",
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
        std::process::id()
    );
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = f.write_all(line.as_bytes());
    }
}

/// Sends panics to the log too: without a terminal they would vanish.
pub fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        error(format!("panic: {info}"));
        default(info);
    }));
}
