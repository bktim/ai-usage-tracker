//! "Open at Login" via a per-user LaunchAgent. Unlike `SMAppService` this needs no signed
//! app bundle, so it works for `cargo install`ed binaries too.

use std::path::{Path, PathBuf};

pub const LABEL: &str = "dev.aiu.tray";

pub fn plist_path() -> Option<PathBuf> {
    Some(
        dirs::home_dir()?
            .join("Library/LaunchAgents")
            .join(format!("{LABEL}.plist")),
    )
}

pub fn is_enabled() -> bool {
    plist_path().is_some_and(|p| p.exists())
}

pub fn set_enabled(on: bool) -> std::io::Result<()> {
    let path = plist_path().ok_or_else(|| std::io::Error::other("no home directory"))?;
    if !on {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        };
    }
    write(&path, &std::env::current_exe()?)
}

/// If Open at Login is on with a LaunchAgent from aiu 0.3 (which started the app through
/// `$SHELL -lic`, broken for fish and other non-POSIX shells), or one whose binary is gone,
/// rewrites it. It keeps pointing at the binary it named while that still exists, so
/// running another copy of aiu never takes over Open at Login.
pub fn update_if_outdated() -> std::io::Result<bool> {
    let Some(path) = plist_path().filter(|p| p.exists()) else {
        return Ok(false);
    };
    let current = std::fs::read_to_string(&path)?;
    let args = program_arguments(&current);
    let (named, up_to_date) = match args.as_slice() {
        [exe, tray, env] if tray == "--tray" && env == "--shell-env" => (Some(exe.clone()), true),
        // 0.3: [shell, "-lic", "exec \"$0\" --tray", exe]
        [_, flags, _, exe] if flags == "-lic" => (Some(exe.clone()), false),
        _ => (None, false),
    };
    let named = named.map(PathBuf::from).filter(|p| p.exists());
    if up_to_date && named.is_some() {
        return Ok(false);
    }
    let exe = match named {
        Some(exe) => exe,
        None => std::env::current_exe()?,
    };
    write(&path, &exe)?;
    Ok(true)
}

/// The `<string>` values of a plist's ProgramArguments array.
fn program_arguments(plist: &str) -> Vec<String> {
    let Some(start) = plist.find("<key>ProgramArguments</key>") else {
        return Vec::new();
    };
    let rest = &plist[start..];
    let array = &rest[..rest.find("</array>").unwrap_or(rest.len())];
    array
        .split("<string>")
        .skip(1)
        .filter_map(|s| s.split_once("</string>").map(|(v, _)| xml_unescape(v)))
        .collect()
}

fn write(path: &Path, exe: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(path.parent().expect("has parent"))?;
    // Write then rename, so launchd never reads half a file.
    let tmp = path.with_extension("plist.tmp");
    std::fs::write(&tmp, plist(exe))?;
    std::fs::rename(&tmp, path)
}

/// Starts `aiu --tray --shell-env` directly; the app itself loads PATH (for `gh`, `agy`, …)
/// and API keys from your login shell, whatever shell that is.
fn plist(exe: &Path) -> String {
    let args = [&*exe.to_string_lossy(), "--tray", "--shell-env"]
        .map(|a| format!("    <string>{}</string>", xml_escape(a)))
        .join("\n");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{LABEL}</string>
  <key>ProgramArguments</key>
  <array>
{args}
  </array>
  <key>RunAtLoad</key><true/>
  <key>ProcessType</key><string>Interactive</string>
  <key>StandardOutPath</key><string>/dev/null</string>
  <key>StandardErrorPath</key><string>/dev/null</string>
</dict>
</plist>
"#
    )
}

fn xml_unescape(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&gt;", ">")
        .replace("&lt;", "<")
        .replace("&amp;", "&")
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_binary_from_an_old_plist() {
        let old = r#"<plist version="1.0"><dict>
  <key>Label</key><string>dev.aiu.tray</string>
  <key>ProgramArguments</key>
  <array>
    <string>/bin/zsh</string>
    <string>-lic</string>
    <string>exec &quot;$0&quot; --tray</string>
    <string>/Users/me/.cargo/bin/aiu</string>
  </array>
  <key>StandardOutPath</key><string>/dev/null</string>
</dict></plist>"#;
        let args = program_arguments(old);
        assert_eq!(args.len(), 4);
        assert_eq!(args[2], r#"exec "$0" --tray"#);
        assert_eq!(args[3], "/Users/me/.cargo/bin/aiu");
    }

    #[test]
    fn plist_runs_tray_with_shell_env() {
        let p = plist(Path::new(
            "/Applications/AI Usage & Co.app/Contents/MacOS/aiu",
        ));
        assert!(p.contains(
            "<string>/Applications/AI Usage &amp; Co.app/Contents/MacOS/aiu</string>\n    \
             <string>--tray</string>\n    <string>--shell-env</string>"
        ));
        assert!(!p.contains("$0"));
        assert_eq!(
            program_arguments(&p),
            [
                "/Applications/AI Usage & Co.app/Contents/MacOS/aiu",
                "--tray",
                "--shell-env"
            ]
        );
        assert!(p.contains("<key>RunAtLoad</key><true/>"));

        // macOS's own validator must accept it.
        let file = std::env::temp_dir().join(format!("aiu-test-{}.plist", std::process::id()));
        std::fs::write(&file, &p).unwrap();
        let lint = std::process::Command::new("/usr/bin/plutil")
            .arg("-lint")
            .arg(&file)
            .output()
            .unwrap();
        let _ = std::fs::remove_file(&file);
        assert!(
            lint.status.success(),
            "{}",
            String::from_utf8_lossy(&lint.stdout)
        );
    }
}
