# Changelog

All notable changes. Versions follow [Semantic Versioning](https://semver.org).

## Unreleased

### Added

- MiniMax: the pay-as-you-go balance from its documented Admin API, via
  `MINIMAX_ADMIN_API_KEY` or a key pasted into the menu-bar app. It needs a MiniMax Admin Key
  (invite-only beta); ordinary API keys can't read the balance.
- SiliconFlow: the prepaid API balance (USD) from its documented user-info endpoint, via
  `SILICONFLOW_API_KEY` or a key pasted into the menu-bar app.
- A static Linux arm64 binary (`aiu-…-linux-arm64.tar.gz`) in every release, also through
  Homebrew.

### Fixed

- A damaged system CA bundle no longer crashes aiu; each configured provider says what is
  wrong. Neither does an absurd expiry date in Grok's login file.
- An unreadable or damaged OpenCode `auth.json`, or an unreadable Cursor database, is reported
  as such instead of as "not configured".
- A home directory like `/dev/null` (common for service accounts) counts as "nothing
  configured" (exit status `1`), not as a failure of each provider.

## 0.4.0 — unreleased

### Security

- Keychain items are read with the macOS Security framework instead of `/usr/bin/security`:
  "Always Allow" now trusts aiu only, not every program that can run `security`. API keys
  pasted into the menu-bar app are stored the same way (readable by aiu only); keys saved by
  0.3 are replaced when saved again.
- Error messages about unreadable login files no longer quote their contents (a JSON error
  could repeat a value from the file in the menu, the cache and the log).
- Dependencies updated past known advisories (rustls, rustls-webpki, serde_json, h2, url);
  `cargo audit` runs in CI and before every release.
- The cache directory is private to you (0700, files 0600), and login fingerprints in it are
  keyed with a random local secret.
- HTTPS only: a redirect to plain HTTP is refused.
- Release workflow: least-privilege permissions, actions pinned to commits, build
  attestations for every download.
- The `browser-cookie` fallback for OpenCode Go is gone (it needed access to all of a
  browser's cookies); use the Go API key, or set `OPENCODE_GO_AUTH_COOKIE` yourself.

### Added

- Gemini CLI, Cursor and OpenRouter; OpenCode Go through its documented API.
- Moonshot (Kimi): the prepaid API balance from its documented endpoint, via
  `MOONSHOT_API_KEY` or a key pasted into the menu-bar app.
- Menu-bar setup dialogs, `aiu --watch`, instant output from the last known numbers, a
  countdown when every provider is used up.
- `aiu --uninstall` removes everything aiu created.
- Release archives and the app carry the license notices of all bundled crates.

### Changed

- The menu-bar app leaves a provider alone for 15 minutes after its login was rejected or
  expired (until you sign in again), instead of retrying every minute.
- A provider answer in an unknown format is an error, never a made-up 0 % or 100 %
  (Antigravity, Grok, and any value that isn't a number).
- Only one aiu process renews an expired Grok token at a time.
- The app's executable is aiu itself (no shell-script launcher), ready for notarization.
- Provider logos that macOS can't draw (older versions) are left out instead of crashing.

## 0.3.0

- Seven providers (Claude, ChatGPT/Codex, Grok, GitHub Copilot, Google Antigravity,
  OpenCode Go, DeepSeek), the status-bar line (`--line`) and the macOS menu-bar app.
