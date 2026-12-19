//! Optional user config: `$AIU_CONFIG`, else `$XDG_CONFIG_HOME/aiu/config.toml`,
//! else `~/.config/aiu/config.toml`.

use std::path::PathBuf;

use clap::ValueEnum;
use serde::Deserialize;

use crate::providers::ProviderId;

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    /// Providers never to query unless asked for with --provider.
    #[serde(default)]
    disabled: Vec<String>,
}

pub fn path() -> Option<PathBuf> {
    let env = |name| std::env::var_os(name).filter(|v| !v.is_empty());
    if let Some(p) = env("AIU_CONFIG") {
        return Some(PathBuf::from(p));
    }
    let base = env("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".config")))?;
    Some(base.join("aiu").join("config.toml"))
}

/// Providers disabled in the config file and in `AIU_DISABLE` (comma-separated).
/// Problems are reported as warnings: a broken config should not break the tool.
pub fn disabled_providers(warn: &mut impl FnMut(String)) -> Vec<ProviderId> {
    let mut names = Vec::new();

    if let Some(path) = path() {
        match std::fs::read_to_string(&path) {
            Ok(raw) => match toml::from_str::<File>(&raw) {
                Ok(file) => names.extend(
                    file.disabled
                        .into_iter()
                        .map(|n| (n, path.display().to_string())),
                ),
                Err(e) => warn(format!("ignoring {}: {}", path.display(), e.message())),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => warn(format!("cannot read {}: {e}", path.display())),
        }
    }
    if let Ok(list) = std::env::var("AIU_DISABLE") {
        names.extend(
            list.split(',')
                .map(str::trim)
                .filter(|n| !n.is_empty())
                .map(|n| (n.to_string(), "AIU_DISABLE".to_string())),
        );
    }

    resolve(names, warn)
}

/// Rewrites the config file with this `disabled` list (the only setting it holds).
/// Used by the menu-bar app's Providers toggles.
#[cfg(target_os = "macos")]
pub fn save_disabled(disabled: &[ProviderId]) -> std::io::Result<()> {
    let path = path().ok_or_else(|| std::io::Error::other("no home directory"))?;
    write_atomic(&path, &render_disabled(disabled))
}

/// Writes via a temporary file and a rename, so a reader (or a crash) never sees half a
/// file. A symlinked config (dotfiles) is followed, so the link stays a link.
#[cfg(target_os = "macos")]
fn write_atomic(path: &std::path::Path, contents: &str) -> std::io::Result<()> {
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = target.with_extension(format!("toml.tmp{}", std::process::id()));
    std::fs::write(&tmp, contents)?;
    std::fs::rename(&tmp, &target).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

#[cfg(target_os = "macos")]
fn render_disabled(disabled: &[ProviderId]) -> String {
    let names: Vec<String> = disabled
        .iter()
        .filter_map(|p| p.to_possible_value())
        .map(|v| format!("\"{}\"", v.get_name()))
        .collect();
    format!(
        "# Providers aiu never queries (also toggled from the menu-bar app).\ndisabled = [{}]\n",
        names.join(", ")
    )
}

/// Maps `(name, where it came from)` pairs to providers, warning about unknown names.
fn resolve(names: Vec<(String, String)>, warn: &mut impl FnMut(String)) -> Vec<ProviderId> {
    names
        .into_iter()
        .filter_map(|(name, origin)| match ProviderId::from_str(&name, true) {
            Ok(id) => Some(id),
            Err(_) => {
                warn(format!("unknown provider \"{name}\" in {origin}"));
                None
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_config_and_resolves_names() {
        let file: File = toml::from_str(r#"disabled = ["deepseek", "GitHub", "nope"]"#).unwrap();
        let names = file
            .disabled
            .into_iter()
            .map(|n| (n, "cfg".to_string()))
            .collect();
        let mut warnings = Vec::new();
        let ids = resolve(names, &mut |w| warnings.push(w));
        assert_eq!(ids, [ProviderId::Deepseek, ProviderId::Copilot]);
        assert_eq!(warnings, [r#"unknown provider "nope" in cfg"#]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn saved_list_parses_back() {
        let raw = render_disabled(&[ProviderId::Claude, ProviderId::Deepseek]);
        let file: File = toml::from_str(&raw).unwrap();
        assert_eq!(file.disabled, ["claude", "deepseek"]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn atomic_write_keeps_symlinks() {
        let dir = std::env::temp_dir().join(format!("aiu-config-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let real = dir.join("real.toml");
        let link = dir.join("config.toml");
        std::fs::write(&real, "old").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        write_atomic(&link, "new").unwrap();
        let still_link = std::fs::symlink_metadata(&link).unwrap().is_symlink();
        let contents = std::fs::read_to_string(&real).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(still_link);
        assert_eq!(contents, "new");
    }

    #[test]
    fn rejects_unknown_keys() {
        assert!(toml::from_str::<File>("disable = [\"deepseek\"]").is_err());
        assert!(toml::from_str::<File>("").unwrap().disabled.is_empty());
    }
}
