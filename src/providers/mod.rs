mod antigravity;
mod claude;
mod codex;
mod copilot;
mod cursor;
pub mod deepseek;
mod gemini;
mod grok;
pub mod minimax;
pub mod moonshot;
mod opencode;
pub mod openrouter;
pub mod siliconflow;

use std::time::Duration;

use chrono::{DateTime, TimeZone, Utc};
use reqwest::blocking::Client;
use serde::Serialize;

use crate::model::{FetchError, Usage};

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Deserialize,
    Serialize,
    clap::ValueEnum,
)]
#[serde(rename_all = "lowercase")]
pub enum ProviderId {
    #[value(alias = "anthropic")]
    Claude,
    #[value(alias = "chatgpt", alias = "openai")]
    Codex,
    #[value(alias = "gemini-cli")]
    Gemini,
    Cursor,
    #[value(alias = "github", alias = "gh")]
    Copilot,
    #[value(alias = "google", alias = "agy")]
    Antigravity,
    #[value(alias = "xai")]
    Grok,
    Opencode,
    Openrouter,
    Deepseek,
    #[value(alias = "kimi")]
    Moonshot,
    Siliconflow,
    Minimax,
}

impl ProviderId {
    pub const ALL: [ProviderId; 13] = [
        ProviderId::Claude,
        ProviderId::Codex,
        ProviderId::Gemini,
        ProviderId::Cursor,
        ProviderId::Copilot,
        ProviderId::Antigravity,
        ProviderId::Grok,
        ProviderId::Opencode,
        ProviderId::Openrouter,
        ProviderId::Deepseek,
        ProviderId::Moonshot,
        ProviderId::Siliconflow,
        ProviderId::Minimax,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            ProviderId::Claude => "Claude",
            ProviderId::Codex => "ChatGPT / Codex",
            ProviderId::Grok => "Grok",
            ProviderId::Copilot => "GitHub Copilot",
            ProviderId::Antigravity => "Google Antigravity",
            ProviderId::Opencode => "OpenCode Go",
            ProviderId::Deepseek => "DeepSeek",
            ProviderId::Moonshot => "Moonshot (Kimi)",
            ProviderId::Siliconflow => "SiliconFlow",
            ProviderId::Minimax => "MiniMax",
            ProviderId::Gemini => "Gemini CLI",
            ProviderId::Cursor => "Cursor",
            ProviderId::Openrouter => "OpenRouter",
        }
    }

    /// Compact name for tight spaces (menu rows, status lines).
    pub fn short_name(self) -> &'static str {
        match self {
            ProviderId::Claude => "Claude",
            ProviderId::Codex => "Codex",
            ProviderId::Grok => "Grok",
            ProviderId::Copilot => "Copilot",
            ProviderId::Antigravity => "Antigravity",
            ProviderId::Opencode => "OpenCode",
            ProviderId::Deepseek => "DeepSeek",
            ProviderId::Moonshot => "Moonshot",
            ProviderId::Siliconflow => "SiliconFlow",
            ProviderId::Minimax => "MiniMax",
            ProviderId::Gemini => "Gemini",
            ProviderId::Cursor => "Cursor",
            ProviderId::Openrouter => "OpenRouter",
        }
    }

    pub fn setup_hint(self) -> &'static str {
        match self {
            ProviderId::Claude => "log in with Claude Code (`claude`, then /login)",
            ProviderId::Codex => "run `codex login` and sign in with ChatGPT",
            ProviderId::Grok => "run `grok login`",
            ProviderId::Copilot => "run `gh auth login` or set GH_TOKEN",
            ProviderId::Antigravity => "run `agy` and sign in with Google",
            ProviderId::Opencode => "run `opencode auth login` and choose OpenCode Go",
            ProviderId::Deepseek => "set DEEPSEEK_API_KEY",
            ProviderId::Moonshot => "set MOONSHOT_API_KEY (from platform.kimi.ai)",
            ProviderId::Siliconflow => "set SILICONFLOW_API_KEY (from cloud.siliconflow.com)",
            ProviderId::Minimax => {
                "set MINIMAX_ADMIN_API_KEY (an Admin Key from platform.minimax.io)"
            }
            ProviderId::Gemini => "run `gemini` and sign in with Google",
            ProviderId::Cursor => "sign in to the Cursor app",
            ProviderId::Openrouter => "set OPENROUTER_API_KEY",
        }
    }

    /// How to set this provider up, for the menu-bar app's onboarding dialog.
    #[cfg(target_os = "macos")]
    pub fn setup(self) -> Setup {
        match self {
            ProviderId::Claude => Setup::SignIn {
                program: "claude",
                command: "claude",
                steps: "When Claude Code opens, type /login and sign in with your Claude Pro, \
                        Max or Team plan.",
                install_url: Some("https://claude.com/claude-code"),
            },
            ProviderId::Codex => Setup::SignIn {
                program: "codex",
                command: "codex login",
                steps: "Choose \"Sign in with ChatGPT\" (not an API key).",
                install_url: Some("https://github.com/openai/codex"),
            },
            ProviderId::Grok => Setup::SignIn {
                program: "grok",
                command: "grok login",
                steps: "Sign in with the account that has your Grok subscription.",
                install_url: Some("https://x.ai/cli"),
            },
            ProviderId::Copilot => Setup::SignIn {
                program: "gh",
                command: "gh auth login",
                steps: "Sign in to the GitHub account that has Copilot.",
                install_url: Some("https://cli.github.com"),
            },
            ProviderId::Antigravity => Setup::SignIn {
                program: "agy",
                command: "agy",
                steps: "Sign in with Google when the Antigravity CLI asks.",
                install_url: Some("https://antigravity.google"),
            },
            ProviderId::Deepseek => Setup::ApiKey {
                env: deepseek::KEY_ENV,
                keys_url: "https://platform.deepseek.com/api_keys",
                keychain_service: deepseek::KEYCHAIN_SERVICE,
            },
            ProviderId::Moonshot => Setup::ApiKey {
                env: moonshot::KEY_ENV,
                keys_url: "https://platform.kimi.ai/console/api-keys",
                keychain_service: moonshot::KEYCHAIN_SERVICE,
            },
            ProviderId::Siliconflow => Setup::ApiKey {
                env: siliconflow::KEY_ENV,
                keys_url: "https://cloud.siliconflow.com/account/ak",
                keychain_service: siliconflow::KEYCHAIN_SERVICE,
            },
            // Admin Keys are invite-only for now; this page says how to get one.
            ProviderId::Minimax => Setup::ApiKey {
                env: minimax::KEY_ENV,
                keys_url: "https://platform.minimax.io/docs/api-reference/admin/overview",
                keychain_service: minimax::KEYCHAIN_SERVICE,
            },
            ProviderId::Openrouter => Setup::ApiKey {
                env: openrouter::KEY_ENV,
                keys_url: "https://openrouter.ai/settings/keys",
                keychain_service: openrouter::KEYCHAIN_SERVICE,
            },
            ProviderId::Opencode => Setup::SignIn {
                program: "opencode",
                command: "opencode auth login",
                steps: "Choose OpenCode Go and paste your Go API key (from opencode.ai).",
                install_url: Some("https://opencode.ai"),
            },
            ProviderId::Gemini => Setup::SignIn {
                program: "gemini",
                command: "gemini",
                steps: "Choose \"Sign in with Google\" when Gemini CLI asks.",
                install_url: Some("https://github.com/google-gemini/gemini-cli"),
            },
            ProviderId::Cursor => Setup::App {
                app: "Cursor",
                steps: "Open Cursor and sign in; aiu reads the app's login.",
                download_url: "https://cursor.com/download",
            },
        }
    }

    /// Environment variables that choose which account (or key) this provider reads.
    pub fn account_env(self) -> &'static [&'static str] {
        match self {
            ProviderId::Claude => &["CLAUDE_CONFIG_DIR"],
            ProviderId::Codex => &["CODEX_HOME"],
            ProviderId::Gemini => &[
                "GOOGLE_CLOUD_PROJECT",
                "GOOGLE_CLOUD_PROJECT_ID",
                "GEMINI_OAUTH_CLIENT_ID",
                "GEMINI_OAUTH_CLIENT_SECRET",
            ],
            ProviderId::Cursor => &["CURSOR_STATE_DB"],
            ProviderId::Copilot => &[
                "GH_TOKEN",
                "GITHUB_TOKEN",
                "GH_CONFIG_DIR",
                "XDG_CONFIG_HOME",
            ],
            ProviderId::Antigravity => &["ANTIGRAVITY_CLI_PATH"],
            ProviderId::Grok => &["GROK_HOME"],
            ProviderId::Opencode => &[
                "OPENCODE_GO_API_KEY",
                "OPENCODE_GO_WORKSPACE_ID",
                "OPENCODE_GO_AUTH_COOKIE",
                "XDG_DATA_HOME",
            ],
            ProviderId::Openrouter => &[openrouter::KEY_ENV],
            ProviderId::Deepseek => &[deepseek::KEY_ENV],
            ProviderId::Moonshot => &[moonshot::KEY_ENV],
            ProviderId::Siliconflow => &[siliconflow::KEY_ENV],
            ProviderId::Minimax => &[minimax::KEY_ENV],
        }
    }

    /// Where this provider's login lives.
    fn stores(self) -> Vec<Store> {
        match self {
            ProviderId::Claude => claude::stores(),
            ProviderId::Codex => codex::stores(),
            ProviderId::Gemini => gemini::stores(),
            ProviderId::Cursor => cursor::stores(),
            ProviderId::Copilot => copilot::stores(),
            ProviderId::Antigravity => antigravity::stores(),
            ProviderId::Grok => grok::stores(),
            ProviderId::Opencode => opencode::stores(),
            ProviderId::Openrouter => vec![Store::keychain(openrouter::KEYCHAIN_SERVICE, None)],
            ProviderId::Deepseek => vec![Store::keychain(deepseek::KEYCHAIN_SERVICE, None)],
            ProviderId::Moonshot => vec![Store::keychain(moonshot::KEYCHAIN_SERVICE, None)],
            ProviderId::Siliconflow => vec![Store::keychain(siliconflow::KEYCHAIN_SERVICE, None)],
            ProviderId::Minimax => vec![Store::keychain(minimax::KEYCHAIN_SERVICE, None)],
        }
    }

    /// A fingerprint of the login this process would use for this provider: a hash of the
    /// home directory, [`Self::account_env`] and the state of its login stores. It changes
    /// when the account does, also when another account logs in to the same store, and
    /// reveals no secret.
    ///
    /// Working it out starts `security` (and for Cursor `sqlite3`), so one process reuses
    /// an answer for a few seconds: a single `aiu --line` needs it several times.
    pub fn account_key(self) -> String {
        #[cfg(not(test))]
        {
            use std::collections::HashMap;
            use std::sync::Mutex;
            use std::time::Instant;
            const REUSE_FOR: Duration = Duration::from_secs(5);
            static MEMO: Mutex<Option<HashMap<ProviderId, (Instant, String)>>> = Mutex::new(None);
            if let Ok(memo) = MEMO.lock() {
                if let Some((at, key)) = memo.as_ref().and_then(|m| m.get(&self)) {
                    if at.elapsed() < REUSE_FOR {
                        return key.clone();
                    }
                }
            }
            let key = self.compute_account_key();
            if let Ok(mut memo) = MEMO.lock() {
                memo.get_or_insert_with(HashMap::new)
                    .insert(self, (Instant::now(), key.clone()));
            }
            key
        }
        #[cfg(test)]
        self.compute_account_key()
    }

    fn compute_account_key(self) -> String {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        // Keyed with a random secret of this machine: the env values hashed below can be API
        // keys, and the result is stored in the cache.
        hash.update(crate::paths::local_salt());
        for name in std::iter::once("HOME").chain(self.account_env().iter().copied()) {
            hash.update(name.as_bytes());
            hash.update(b"=");
            if let Some(v) = std::env::var_os(name) {
                hash.update(v.as_encoded_bytes());
            }
            hash.update(b"\0");
        }
        for store in self.stores() {
            hash.update(store.stamp().as_bytes());
            hash.update(b"\0");
        }
        hash.finalize()[..8]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    pub fn fetch(self, ctx: &Ctx) -> Result<Usage, FetchError> {
        let mut usage = self.fetch_raw(ctx)?;
        if usage.drop_invalid() > 0 && usage.meters.is_empty() {
            return Err(FetchError::Failed(
                "the provider's answer had no valid numbers — its format may have changed".into(),
            ));
        }
        Ok(usage)
    }

    fn fetch_raw(self, ctx: &Ctx) -> Result<Usage, FetchError> {
        match self {
            ProviderId::Claude => claude::fetch(ctx),
            ProviderId::Codex => codex::fetch(ctx),
            ProviderId::Grok => grok::fetch(ctx),
            ProviderId::Copilot => copilot::fetch(ctx),
            ProviderId::Antigravity => antigravity::fetch(ctx),
            ProviderId::Opencode => opencode::fetch(ctx),
            ProviderId::Deepseek => deepseek::fetch(ctx),
            ProviderId::Moonshot => moonshot::fetch(ctx),
            ProviderId::Siliconflow => siliconflow::fetch(ctx),
            ProviderId::Minimax => minimax::fetch(ctx),
            ProviderId::Gemini => gemini::fetch(ctx),
            ProviderId::Cursor => cursor::fetch(ctx),
            ProviderId::Openrouter => openrouter::fetch(ctx),
        }
    }
}

pub struct Ctx {
    client: Result<Client, String>,
    /// Budget for each network request and credential helper.
    pub timeout: Duration,
}

/// What setting a provider up takes.
#[cfg(target_os = "macos")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setup {
    /// Sign in with the provider's own CLI: `command` runs in Terminal.
    SignIn {
        program: &'static str,
        command: &'static str,
        steps: &'static str,
        install_url: Option<&'static str>,
    },
    /// An API key: from the environment variable, or pasted into aiu (kept in the Keychain).
    ApiKey {
        env: &'static str,
        keys_url: &'static str,
        keychain_service: &'static str,
    },
    /// Sign in to a desktop app, whose login aiu reads.
    App {
        app: &'static str,
        steps: &'static str,
        download_url: &'static str,
    },
}

/// Whether `program` is on `PATH` (or is an existing path).
#[cfg(target_os = "macos")]
pub fn installed(program: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let runnable = |p: &std::path::Path| {
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    if program.contains('/') {
        return runnable(std::path::Path::new(program));
    }
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| runnable(&dir.join(program))))
}

impl Ctx {
    pub fn new(timeout: Duration) -> Self {
        Ctx {
            client: crate::http::client(timeout),
            timeout,
        }
    }

    /// The HTTP client. Ask for it after reading the login, so a provider that isn't set up
    /// says so even where no secure connection is possible.
    fn client(&self) -> Result<&Client, FetchError> {
        self.client
            .as_ref()
            .map_err(|e| FetchError::Failed(e.clone()))
    }
}

/// Reads an environment variable, treating unset, empty and whitespace-only values alike.
fn env_nonempty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// A place a provider keeps its login.
enum Store {
    File(std::path::PathBuf),
    #[cfg(target_os = "macos")]
    Keychain {
        service: String,
        account: Option<String>,
    },
    /// Something that names the account (hashed, never stored as is).
    Name(Option<String>),
}

impl Store {
    /// A Keychain item on macOS; nothing elsewhere.
    #[allow(unused_variables)]
    fn keychain(service: &str, account: Option<&str>) -> Store {
        #[cfg(target_os = "macos")]
        return Store::Keychain {
            service: service.into(),
            account: account.map(Into::into),
        };
        #[cfg(not(target_os = "macos"))]
        Store::Name(None)
    }

    /// Changes whenever the login in it does: a file's size and modification time, or a
    /// Keychain item's attributes, its modification date among them. Reading those never
    /// asks for access, unlike reading the secret. A token refresh changes it too, which
    /// costs one extra fetch, never wrong numbers.
    fn stamp(&self) -> String {
        match self {
            Store::File(path) => match std::fs::metadata(path) {
                Ok(m) => {
                    let modified = m
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map_or(0, |d| d.as_nanos());
                    format!("file {} {modified}", m.len())
                }
                Err(_) => "no file".into(),
            },
            #[cfg(target_os = "macos")]
            Store::Keychain { service, account } => {
                let mut args = vec!["find-generic-password", "-s", service];
                if let Some(a) = account {
                    args.extend(["-a", a]);
                }
                // Without -w: the item's attributes only, not its secret.
                match crate::cmd::run("/usr/bin/security", &args, Duration::from_secs(3)) {
                    Ok(out) if out.success() => out.stdout,
                    Ok(out) if out.code == Some(44) => "no item".into(),
                    _ => "unknown".into(),
                }
            }
            Store::Name(name) => format!("name {name:?}"),
        }
    }
}

/// An API key from `env`, else (macOS) the one pasted into the menu-bar app, saved in the
/// Keychain as `keychain_service`.
fn api_key(env: &str, keychain_service: &str, timeout: Duration) -> Result<String, FetchError> {
    if let Some(key) = env_nonempty(env) {
        return Ok(key);
    }
    #[cfg(target_os = "macos")]
    match keychain_password(keychain_service, None, timeout) {
        Ok(Some(key)) => return Ok(key),
        Ok(None) => {}
        Err(e) => return Err(FetchError::Failed(e)),
    }
    let _ = (keychain_service, timeout);
    Err(FetchError::NotConfigured(api_key_missing(env)))
}

/// Why an API key provider is not set up. Outside macOS there is no Keychain (and no
/// menu-bar app to paste a key into), so the environment variable is the only way.
fn api_key_missing(env: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("{env} not set")
    } else {
        format!("{env} not set (no Keychain here: export it in your shell profile)")
    }
}

/// Reads a credentials file: missing means "not configured", any other error is a failure.
fn read_credentials_file(path: &std::path::Path) -> Result<String, FetchError> {
    read_if_exists(path)
        .map_err(FetchError::Failed)?
        .ok_or_else(|| FetchError::NotConfigured(format!("{} not found", path.display())))
}

/// Reads a text file: `Ok(None)` if there is none, `Err` (a message for the user) if it
/// exists but could not be read.
fn read_if_exists(path: &std::path::Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(raw) => Ok(Some(raw)),
        Err(e) if crate::paths::is_missing(&e) => Ok(None),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

/// Reads a generic password from the login keychain. `Ok(None)` if there is no such item;
/// `Err` (a message for the user) if it exists but could not be read.
///
/// Read in-process with the Security framework, not via `/usr/bin/security`: when macOS
/// asks, "Always Allow" then trusts aiu only. Allowing `/usr/bin/security` instead would
/// let every program on the Mac read another tool's login through it, silently.
#[cfg(target_os = "macos")]
fn keychain_password(
    service: &str,
    account: Option<&str>,
    timeout: Duration,
) -> Result<Option<String>, String> {
    /// errSecItemNotFound, errSecUserCanceled, errSecAuthFailed, errSecInteractionNotAllowed.
    const NOT_FOUND: i32 = -25300;
    const CANCELED: i32 = -128;
    const AUTH_FAILED: i32 = -25293;
    const NO_INTERACTION: i32 = -25308;

    // macOS may show an "allow access" dialog; give the user time to answer it. The call
    // itself can't be cut short, so it runs on a thread of its own that is left behind if
    // nobody answers.
    let timeout = timeout.max(Duration::from_secs(30));
    let (tx, rx) = std::sync::mpsc::channel();
    let (svc, acct) = (service.to_string(), account.map(str::to_string));
    std::thread::spawn(move || {
        use security_framework::item::{ItemClass, ItemSearchOptions, SearchResult};
        let mut query = ItemSearchOptions::new();
        query
            .class(ItemClass::generic_password())
            .service(&svc)
            .load_data(true)
            .limit(1i64);
        if let Some(a) = &acct {
            query.account(a);
        }
        let result = query.search().map(|found| {
            found.into_iter().find_map(|r| match r {
                SearchResult::Data(d) => Some(d),
                _ => None,
            })
        });
        let _ = tx.send(result.map_err(|e| (e.code(), e.to_string())));
    });

    match rx.recv_timeout(timeout) {
        Ok(Ok(Some(bytes))) => {
            let raw = String::from_utf8(bytes)
                .map_err(|_| format!("keychain item \"{service}\" is not text"))?;
            let raw = raw.trim();
            Ok((!raw.is_empty()).then(|| raw.to_string()))
        }
        Ok(Ok(None)) | Ok(Err((NOT_FOUND, _))) => Ok(None),
        Ok(Err((CANCELED | AUTH_FAILED, _))) => Err(format!(
            "access to keychain item \"{service}\" was denied — choose Always Allow when \
             macOS asks (it trusts aiu only), or Allow for this time"
        )),
        Ok(Err((NO_INTERACTION, _))) => Err(format!(
            "keychain item \"{service}\" is locked and macOS can't ask right now — unlock \
             the login keychain"
        )),
        Ok(Err((_, msg))) => Err(format!("could not read keychain item \"{service}\": {msg}")),
        Err(_) => Err(format!(
            "timed out reading keychain item \"{service}\" — is a macOS access dialog waiting?"
        )),
    }
}

/// Parses a decimal amount, rejecting NaN and infinities.
fn parse_amount(s: &str) -> Option<f64> {
    s.trim().parse().ok().filter(|v: &f64| v.is_finite())
}

fn unix_to_utc(secs: i64) -> Option<DateTime<Utc>> {
    Utc.timestamp_opt(secs, 0).single()
}

/// `now + secs`, or `None` for negative, non-finite or absurd (> ~10 years) values.
fn in_seconds(secs: f64) -> Option<DateTime<Utc>> {
    const MAX_SECS: f64 = 10.0 * 366.0 * 86_400.0;
    if !(0.0..=MAX_SECS).contains(&secs) {
        return None;
    }
    Utc::now().checked_add_signed(chrono::Duration::seconds(secs as i64))
}

/// Upper-cases the first letter: "plus" -> "Plus".
fn title_case(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::in_seconds;

    #[test]
    fn a_missing_api_key_says_where_to_put_it() {
        let msg = super::api_key_missing("DEEPSEEK_API_KEY");
        assert!(msg.starts_with("DEEPSEEK_API_KEY not set"), "{msg}");
        if cfg!(target_os = "macos") {
            assert_eq!(msg, "DEEPSEEK_API_KEY not set");
        } else {
            // No Keychain and no menu-bar app to paste into: the variable is the only way.
            assert!(msg.contains("no Keychain"), "{msg}");
            assert!(msg.contains("shell profile"), "{msg}");
        }
    }

    /// Touches the login keychain (a throwaway item), so it only runs when asked for:
    /// `cargo test -- --ignored keychain_round_trip`.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn keychain_round_trip() {
        use security_framework::passwords::{delete_generic_password, set_generic_password};
        let service = "aiu-review-test";
        let _ = delete_generic_password(service, "aiu");
        let t = std::time::Duration::from_secs(5);
        assert_eq!(super::keychain_password(service, None, t), Ok(None));
        set_generic_password(service, "aiu", b"  value-123\n").unwrap();
        let read = super::keychain_password(service, None, t);
        let with_account = super::keychain_password(service, Some("aiu"), t);
        let other_account = super::keychain_password(service, Some("nobody"), t);
        delete_generic_password(service, "aiu").unwrap();
        assert_eq!(read, Ok(Some("value-123".into())));
        assert_eq!(with_account, Ok(Some("value-123".into())));
        assert_eq!(other_account, Ok(None));
    }

    #[test]
    fn in_seconds_rejects_bad_values() {
        assert!(in_seconds(60.0).is_some());
        assert!(in_seconds(-1.0).is_none());
        assert!(in_seconds(f64::NAN).is_none());
        assert!(in_seconds(1e300).is_none());
    }
}
