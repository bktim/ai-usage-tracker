# aiu — AI usage

[![CI](https://github.com/bktim/ai-usage-tracker/actions/workflows/ci.yml/badge.svg)](https://github.com/bktim/ai-usage-tracker/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/bktim/ai-usage-tracker)](https://github.com/bktim/ai-usage-tracker/releases/latest)
[![Platforms](https://img.shields.io/badge/platform-macOS%20%7C%20Linux-lightgrey)](#install)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](#license)

See how much of your AI subscription limits you have used — **Claude**, **ChatGPT / Codex**,
**Gemini CLI**, **Cursor**, **GitHub Copilot**, **Google Antigravity**, **Grok**,
**OpenCode Go**, **OpenRouter**, **DeepSeek**, **Moonshot (Kimi)**, **SiliconFlow** and
**MiniMax** — in one place: the terminal, your status bar, or the macOS menu bar.

<p align="center">
  <img src="docs/menu-dark.png" width="500" alt="Menu-bar app: one row per provider with 5-hour and weekly usage and time to reset">
</p>

```
$ aiu
  Claude                                       Max 5x
    5-hour             ━━━━━━━━━━┃─────────────   42%  ↻ 2h 47m (16:42)
    Weekly             ━━━━━┃──────────────────   23%  ↻ 5d 14h (Sat 05:00)

  ChatGPT / Codex                                Plus
    5-hour             ━━━━━━━━━━━━━━━━┃━━─────   76%  ↻ 1h 35m (15:30)
    Weekly             ━━━━━━━┃────────────────   31%  ↻ 3d 4h (Tue 18:10)

  GitHub Copilot                                  Pro
    Premium requests   ━━━━━━━━━━──────────────   41%  123 / 300  ↻ 13d 23h (Jan 1)

  ┃ = even pace: past it, you're using the limit faster than its window
```

Percentages are the share of each limit **already used**; they turn orange at 70 % and red at 90 %.

**Pace.** aiu knows how long each window is (5 hours, a week, …) and when it resets, so
the tick on each bar marks where an even pace through the window would be: fill past the
tick means you are using that limit faster than the window allows. A limit at 99.5 % or
more counts as reached — at that point one more prompt uses it up.

**Instant.** In a terminal, `aiu` prints the last numbers it has (from any earlier run or
the menu-bar app) at once, then updates them in place as the providers answer. Numbers
under a minute old are shown without asking the providers again.

- **No extra setup:** it reuses the logins your CLIs and apps already have (Claude Code,
  Codex, Gemini CLI, Cursor, `gh`, Antigravity, Grok, OpenCode). Providers you aren't
  signed in to are skipped; in the menu bar, **Set Up…** walks you through signing in.
- **Read-only.** It never writes another tool's credentials, and sends them only to that
  provider's own servers. No telemetry, no update checks. (Grok's short-lived token is
  renewed by running the Grok CLI, which updates its own file — see [Grok](#grok).)
- **Pace ticks**, not just percentages: see when you're burning a limit too fast.
- **Fast.** Output appears in milliseconds from the last known numbers, then updates live.
- **Three ways to look:** a terminal table (or `--json`), a one-line summary for status bars
  (herdr, tmux, …) and a macOS menu-bar app.

> [!IMPORTANT]
> aiu is an unofficial tool, not affiliated with Anthropic, OpenAI, Google, Anysphere
> (Cursor), GitHub, xAI, OpenCode, OpenRouter, DeepSeek, Moonshot AI, SiliconFlow or MiniMax. Most providers have no public usage
> API, so aiu uses your subscription login the way their own apps do, against the same private
> endpoints (only OpenCode Go, OpenRouter, DeepSeek, Moonshot, SiliconFlow and MiniMax have documented ones). That is outside
> what those providers officially support: their terms may not allow it, and a provider could
> in principle act on accounts that do it. aiu only *reads* usage, about as often as the
> official apps do — but decide for yourself, per provider; you can turn any of them off
> ([Disabling providers](#disabling-providers)). See [Caveats](#caveats) for what each one uses.

## Install

**Homebrew** (macOS and Linux):

```bash
brew install bktim/tap/aiu              # the command line
brew install --cask bktim/tap/ai-usage  # macOS: the menu-bar app, which includes `aiu`
```

**Download:** each [release](https://github.com/bktim/ai-usage-tracker/releases/latest) has
the menu-bar app (`AI-Usage-…-macos.zip`, macOS 11+, Apple silicon and Intel) and the `aiu`
binary for macOS (universal) and Linux (x86_64 and arm64, static — any distribution), with
`SHA256SUMS`.

**From source** (Rust 1.92 or newer):

```bash
cargo install --git https://github.com/bktim/ai-usage-tracker --locked
```

Then run `aiu`. There is nothing to configure: every provider you're already signed in to
shows up, the rest are skipped.

## Usage

```
aiu                     # all configured providers
aiu -p claude,codex     # only these (always shown, even if not configured or disabled)
aiu -x deepseek         # skip these this run
aiu --all               # also list unconfigured providers with setup hints
aiu --json              # machine-readable output
aiu --watch             # keep the table on screen, updating (Ctrl-C quits)
aiu --line              # one-line summary for status bars
aiu --tray              # macOS menu-bar app (macOS only, see Linux)
aiu --uninstall         # remove everything aiu created (see Uninstall)
aiu --color never       # auto (default) | always | never; auto honours NO_COLOR / CLICOLOR_FORCE
aiu --timeout 5         # per-provider network timeout in seconds (default 10)
```

Exit status: `0` success, `1` no provider configured, `2` at least one configured provider failed.
Hitting a limit is not a failure — it shows as a full red bar, and the exit status stays `0`.

Provider names: `claude` (`anthropic`), `codex` (`chatgpt`, `openai`), `gemini`
(`gemini-cli`), `cursor`, `copilot` (`github`, `gh`), `antigravity` (`google`, `agy`), `grok`
(`xai`), `opencode`, `openrouter`, `deepseek`, `moonshot` (`kimi`), `siliconflow`,
`minimax`.

## Menu-bar app (macOS)

`aiu --tray` puts one small bar per provider in the menu bar, filled with that provider's
most-used limit: green, orange from 70 %, red from 90 %. A prepaid balance (DeepSeek, Moonshot, SiliconFlow, MiniMax) shows a
small green bar while money is left and a full red one once it is used up; a provider that
failed to load shows a dotted bar (⋮). Hover the icon for the numbers behind each bar.

Click it for a card per provider: every limit with a bar, its pace tick, the percentage and
the time until it resets (in red once the limit is reached). Counts such as `123 / 300`
and provider warnings (an exhausted balance, a reached limit) show in the card; hover a row
for the exact reset time. If a refresh fails — say, right after waking the Mac,
before Wi-Fi is back — the card keeps showing the last data it got, marked with when that
was, and the app retries a minute later.

- **When everything is used up** — every enabled provider has hit a limit that blocks it —
  a quiet countdown appears beside the icon (`1h 12m`) until the first one comes back, and
  the menu says which (“Codex back in 1h 12m”). When that reset passes, the app checks at
  once and the countdown gives way to the numbers. No notifications, no blinking. A
  per-model limit next to account-wide ones (Claude's weekly Opus) doesn't count, since
  other models still work; for Antigravity, whose limits are all per model group, a used-up
  group does. `aiu` and `aiu --line` (`⏳ 1h 12m`) show the same.
- **Providers ▸** lists every provider; a tick means it is set up and shown. Clicking one
  that isn't checks it first and turns it on only once it works. If it isn't set up, a
  dialog walks you through it: **Sign In…** opens Terminal on the provider's own login
  command (`grok login`, `codex login`, …) and aiu adds the provider by itself as soon as
  you're signed in; a missing CLI gets a link to its download page; DeepSeek, Moonshot, SiliconFlow
  and MiniMax take an API key, kept in your macOS Keychain. Click a ticked provider to hide it. The choice is saved
  to the config file, so the CLI and `--line` follow it too.
- **Open at Login** starts the app when you log in (a LaunchAgent in `~/Library/LaunchAgents`).
- It refreshes every 5 minutes and soon after the Mac wakes, and also when you point at or
  click the icon if its numbers are over a minute old — so the menu is current when you look,
  without frequent polling while you don't. **Refresh** (⌘R) does it now.
  A provider that answers "too many requests", or turns the login down, is left alone for
  15 minutes (only **Refresh**, or signing in again, asks it sooner) — a lapsed login is
  never retried every minute. Only one instance runs at a time.
- Errors are logged to `~/Library/Logs/aiu.log` (open it with Console.app).

For a double-clickable app without a Dock icon, download `AI-Usage-<version>-macos.zip` from a
release, or build it:

```sh
scripts/bundle-macos.sh /Applications
```

Unless a release says it is notarized, the app is ad-hoc signed, so macOS blocks the first
launch of a downloaded copy. Each release lists its files with `SHA256SUMS` and a GitHub
build attestation; check where a download came from with
`gh attestation verify AI-Usage-<version>-macos.zip --repo bktim/ai-usage-tracker`. Open it once, then allow it in **System Settings → Privacy & Security → Open Anyway**
(on macOS 14 and older, right-click the app → **Open** also works). Or clear the quarantine
flag yourself:

```sh
xattr -dr com.apple.quarantine "/Applications/AI Usage.app"
```

When started from Finder or at login, the app asks your login shell (zsh, bash, fish, nu,
tcsh, …) for its environment once, so `PATH` and API keys from your shell profile are
available, just as in a terminal. The shell gets 10 seconds; if your profile does something
slow or interactive, skip it when `AIU_RESOLVING_SHELL_ENV` is set:

```sh
[ -n "$AIU_RESOLVING_SHELL_ENV" ] || tmux attach   # e.g. in ~/.zshrc
```

<p align="center">
  <img src="docs/menu-light.png" width="500" alt="The same menu in light mode">
</p>

## Status-bar line

```sh
$ aiu --line
Claude 17/32%  Codex 39/22%  Antigravity 0/99%!
```

Per provider: the highest percent used in each window, 5-hour first, then
weekly (and daily/monthly where a provider has them). `!` marks a limit at
90 % or more (or a used-up balance), and `✗` a provider that failed to load and has no
numbers from the last 15 minutes to stand in. The
line is built from the numbers the menu-bar app (or any other run) fetched in the last
5 minutes, or else from its own cache (`~/Library/Caches/aiu/line-*.txt` on macOS, one per
set of providers), so it returns instantly and adds no requests while the app runs.
Without the app, a cache older than 5 minutes is refreshed in the background while the old line is printed. The very first run waits up to 3 seconds for the
providers and otherwise prints `aiu …` while they finish in the background, so a
status bar's timeout never cuts a refresh short.

For [herdr](https://herdr.dev), in `~/.config/herdr/config.toml`:

```toml
[ui]
tab_bar_right = [
  { type = "command", command = "$HOME/.cargo/bin/aiu --line", interval_seconds = 60, timeout_seconds = 5 },
]
```

then `herdr server reload-config`.

In [Claude Code](https://claude.com/claude-code)'s status line, in `~/.claude/settings.json`:

```json
{ "statusLine": { "type": "command", "command": "aiu --line" } }
```

In tmux: `set -g status-right '#(aiu --line)'` with `set -g status-interval 60`.

In [Waybar](https://github.com/Alexays/Waybar), a `custom/aiu` module with
`"exec": "aiu --line", "interval": 60`; in i3blocks or Polybar, the same command with a
60-second interval.

## Linux

The CLI works on Linux the same as on macOS: the table, `--all`, `--json`, `--watch`,
`--line`, `--uninstall` and every provider. The release binaries are static (x86_64 and
arm64), so they run on any distribution. What Linux doesn't have:

- **No menu-bar app.** `aiu --tray` says it needs macOS and exits with status `2`. Use
  `aiu --watch` in a terminal, or `aiu --line` in a status bar (see above).
- **No Keychain.** Logins are read from the files the tools write (`~/.claude/.credentials.json`,
  `~/.codex/auth.json`, `~/.gemini/oauth_creds.json`, …). API keys come only from their
  environment variables (`OPENROUTER_API_KEY`, `DEEPSEEK_API_KEY`, `MOONSHOT_API_KEY`,
  `SILICONFLOW_API_KEY`, `MINIMAX_ADMIN_API_KEY`): export them in your shell profile. `aiu --all`
  says so for each one that is missing.
- The cache lives in `~/.cache/aiu/` (or `$XDG_CACHE_HOME/aiu/`), the config in
  `~/.config/aiu/config.toml` (or `$XDG_CONFIG_HOME/aiu/`).

On a headless machine or in a cron job, aiu never needs a config file, a login or a network
to exit cleanly. The exit statuses are the same everywhere:

- `1`: no provider is set up (also with a home directory that is empty or doesn't exist). The
  message says how to set up each one.
- `2`: a provider is set up but couldn't be read: no network, an unreadable or damaged login
  file, or damaged CA certificates. The message says which, per provider.

CI checks the CLI on Linux with no provider set up, as on a fresh machine: querying
providers (`aiu`, `--all`, `--json`, `--provider`, `--timeout`) explains what to set up and
exits with status `1`, `--line` exits `0`, `--tray` exits `2`, and nothing panics. The test
suite covers these plus `--version`, `--help` and `--uninstall`; the shipped static binaries
get a smaller smoke test. `--watch` runs until you quit it, so CI doesn't run it.

## Disabling providers

To never query a provider you don't use, list it in `~/.config/aiu/config.toml`
(or `$XDG_CONFIG_HOME/aiu/config.toml`, or the file named by `$AIU_CONFIG`):

```toml
disabled = ["deepseek", "copilot"]
```

Or set `AIU_DISABLE=deepseek,copilot` in your shell profile. `-p` still queries a disabled
provider when you ask for it explicitly.

### JSON

```json
{
  "generated_at": "2026-10-17T13:48:28Z",
  "providers": [
    {
      "id": "claude", "name": "Claude", "status": "ok", "plan": "Max 5x",
      "meters": [
        { "label": "5-hour", "kind": "percent", "used_percent": 15.0, "detail": null,
          "resets_at": "2026-10-17T18:30:00Z", "window_seconds": 18000,
          "window_elapsed": 0.07 }
      ],
      "notes": []
    }
  ]
}
```

`status` is `ok`, `error` (with `error`) or `not_configured` (with `error` and `setup_hint`).
Percent meters carry `window_seconds` (the length of the limit's window, or `null`); those
with a known window and reset also carry `window_elapsed`, the share of the window gone (where
an even pace would be). `--json` always asks the providers live. A provider that fails keeps `status: "error"`;
if it had numbers in the last two hours, they come along in the usual fields, with
`usage_from` saying when they were fetched.
Meter `kind` is `percent`, `unlimited` or `balance` (`amount`, `currency`, `detail`).

## Providers

| Provider | Set up with | Shows |
|---|---|---|
| Claude | Claude Code login (`claude`, then `/login`): the Keychain item `Claude Code-credentials` or `~/.claude/.credentials.json` (respects `CLAUDE_CONFIG_DIR`) | 5-hour and weekly limits, per-model weekly limits, extra usage spend |
| ChatGPT / Codex | `codex login`: the Keychain item `Codex Auth` or `$CODEX_HOME/auth.json` / `~/.codex/auth.json` | 5-hour and weekly limits, code-review and other limits, credits |
| Gemini CLI | `gemini`, signed in with Google: `~/.gemini/oauth_creds.json` | Daily quota per model family (Pro, Flash, Flash Lite) |
| Cursor | The Cursor app's login | Monthly plan usage, Auto and API shares, on-demand spend |
| GitHub Copilot | `gh auth login`, or `GH_TOKEN` / `GITHUB_TOKEN` | Monthly premium request / chat / completion quotas |
| Google Antigravity | Antigravity CLI (`agy`) login (binary: `ANTIGRAVITY_CLI_PATH`) | 5-hour and weekly limits per model group (Gemini, Claude/GPT) |
| Grok | `grok login`: `$GROK_HOME/auth.json` or `~/.grok/auth.json` | Weekly (or monthly) allowance, per-product split, on-demand spend, prepaid balance |
| OpenCode Go | `opencode auth login` (OpenCode Go key), or `OPENCODE_GO_API_KEY` | 5-hour, weekly and monthly limits |
| OpenRouter | `OPENROUTER_API_KEY`, or the key pasted into the menu-bar app | Key spending limit and its reset, free-model requests, spend |
| DeepSeek | `DEEPSEEK_API_KEY`, or the key pasted into the menu-bar app | Prepaid balance (DeepSeek has no usage-limit API) |
| Moonshot (Kimi) | `MOONSHOT_API_KEY`, or the key pasted into the menu-bar app | Prepaid balance in USD, with the cash / voucher split (Moonshot has no usage-limit API) |
| SiliconFlow | `SILICONFLOW_API_KEY`, or the key pasted into the menu-bar app | Prepaid balance in USD, with the topped-up / granted split (SiliconFlow has no usage-limit API) |
| MiniMax | `MINIMAX_ADMIN_API_KEY` (an Admin Key), or the key pasted into the menu-bar app | Pay-as-you-go balance, with the cash / voucher / overdraft / owed split |

Keys pasted into the menu-bar app are kept in your login Keychain (`aiu: … API key`),
readable by aiu only. On Linux there is no Keychain: set the environment variable.

### Claude

Log in with a Claude Pro / Max / Team subscription in [Claude Code](https://claude.com/claude-code)
(`claude`, then `/login`). API-key-only setups have no subscription limits and are skipped.
On macOS the first run asks to allow access to the Keychain item (see
[Keychain access](#keychain-access)).

If the login has expired, open Claude Code once — it refreshes the token, and `aiu` picks it up.

### ChatGPT / Codex

```bash
codex login     # sign in with ChatGPT, not an API key
```

### Grok

```bash
grok login      # SuperGrok / Grok Build subscription
```

The Grok CLI's access token only lives a few hours. When it has expired, `aiu` runs `grok models`,
which makes the Grok CLI renew it with its stored refresh token (aiu never writes `auth.json` itself).
Only one aiu process does this at a time — the menu-bar app, a terminal and a status bar
finding the token expired together wait for each other and share the result — but a
renewal can still meet one the Grok CLI starts itself while you use it.
You only need `grok login` again if the refresh token itself is revoked. `XAI_API_KEY`-only setups have no subscription allowance and are skipped.

### Gemini CLI

Sign in to [Gemini CLI](https://github.com/google-gemini/gemini-cli) with your Google account
(free tier, Google AI Pro / Ultra, or Gemini Code Assist):

```bash
gemini          # choose "Sign in with Google"
```

`aiu` reads `~/.gemini/oauth_creds.json` and asks Google's Code Assist API for the same quota
Gemini CLI's `/stats` shows (an internal Google API, `v1internal`).
If your login expires, run `gemini` and sign in again. For automatic renewal in memory,
set both `GEMINI_OAUTH_CLIENT_ID` and `GEMINI_OAUTH_CLIENT_SECRET` for the OAuth client
that issued your refresh token. aiu never writes the login file.
Sign-ins by API key or Vertex AI have no
subscription quota and are skipped. Set `GOOGLE_CLOUD_PROJECT` if you use a specific project.

### Cursor

Sign in to the [Cursor](https://cursor.com) app. `aiu` reads its login read-only from
`~/Library/Application Support/Cursor/User/globalStorage/state.vscdb` (`~/.config/Cursor/…` on
Linux; override with `CURSOR_STATE_DB`) with `sqlite3`, and asks cursor.com for the usage its
dashboard shows.

### GitHub Copilot

```bash
gh auth login   # or: export GITHUB_TOKEN=...
```

### Google Antigravity

Install the Antigravity CLI (`agy`) and sign in with your Google account:

```bash
agy             # follow the sign-in prompt
```

`aiu` queries `agy usage --json` (with `AGY_CLI_DISABLE_AUTO_UPDATE=true`), checking `agy` on `PATH` and then `~/.local/bin/agy`. Set `ANTIGRAVITY_CLI_PATH` to use a custom binary path.

### OpenCode Go

```bash
opencode auth login   # choose OpenCode Go, paste your Go API key
```

`aiu` uses that key (from OpenCode's `auth.json`) or `OPENCODE_GO_API_KEY` with OpenCode's
documented [usage API](https://opencode.ai/docs/go).

Without a key, `aiu` can still read your workspace dashboard: set `OPENCODE_GO_WORKSPACE_ID`
(from `https://opencode.ai/workspace/{WORKSPACE_ID}/go`) and `OPENCODE_GO_AUTH_COOKIE` (the
`auth` cookie of opencode.ai, starts with `Fe26.2**`). This scrapes the page and breaks when
it changes; the key is the better way.

### OpenRouter

```bash
export OPENROUTER_API_KEY="sk-or-..."   # from openrouter.ai/settings/keys
```

Shows the spending limit set on that key (daily, weekly, monthly or lifetime) and what you've
spent, from OpenRouter's documented
[key endpoint](https://openrouter.ai/docs/api-reference/api-keys/get-current-key).

### DeepSeek

```bash
export DEEPSEEK_API_KEY="sk-..."   # from platform.deepseek.com/api_keys
```

### Moonshot (Kimi)

```bash
export MOONSHOT_API_KEY="sk-..."   # from platform.kimi.ai/console/api-keys
```

Shows the available balance (cash plus vouchers, in USD) from Moonshot's documented
[balance endpoint](https://platform.kimi.ai/docs/api/balance) on `api.moonshot.ai`. Only keys
from platform.kimi.ai (formerly platform.moonshot.ai) work: keys from platform.kimi.com or
the China platform, platform.moonshot.cn, belong to separate accounts and are turned down.

### SiliconFlow

```bash
export SILICONFLOW_API_KEY="sk-..."   # from cloud.siliconflow.com/account/ak
```

Shows the total balance (topped up plus granted credit, in USD) from SiliconFlow's documented
[user-info endpoint](https://docs.siliconflow.com/en/api-reference/userinfo/get-user-info) on
`api.siliconflow.com`. aiu reads only the balance fields of that response, not the account
details it also returns. Only keys from the international platform (siliconflow.com) work: keys
from the China platform, siliconflow.cn, belong to separate accounts and are turned down.

### MiniMax

```bash
export MINIMAX_ADMIN_API_KEY="..."   # an Admin Key from platform.minimax.io
```

Shows the available pay-as-you-go amount (cash plus vouchers plus your overdraft limit, minus
what you owe) from MiniMax's documented
[balance endpoint](https://platform.minimax.io/docs/api-reference/admin/account/balance) on
`api.minimax.io`. M Plan quotas, credits and resource packs are not included.

MiniMax only lets **Admin Keys** read the balance; ordinary API keys are turned down. The Admin
API is in invite-only beta: [its overview](https://platform.minimax.io/docs/api-reference/admin/overview)
says how to request access. An Admin Key can also manage your API keys, so treat it with care;
aiu only ever uses it to read the balance.

## How it works and privacy

Each provider module reads that provider's existing login (a file, the macOS Keychain, an
environment variable, or a helper such as `gh` or `agy`) and calls that provider's own API
over HTTPS. Nothing is sent anywhere else, and nothing is stored except:

- `~/.config/aiu/config.toml` — your disabled providers, if you set any;
- a cache (`~/Library/Caches/aiu/` on macOS, `~/.cache/aiu/` on Linux; only you can read
  it) with the last usage numbers per provider (`usage.json`) and the `--line` summaries — no
  credentials. Each entry is tied to a fingerprint of the login it came from, so switching
  accounts never shows another account's numbers: a hash, keyed with a random secret kept
  in the cache (`salt`), of settings such as `CODEX_HOME`, of API keys set in the environment
  (`GH_TOKEN`, `DEEPSEEK_API_KEY`, …), and of the size and modification time of the login's
  file or Keychain item (never its contents). It can't be turned back into a key;
- the LaunchAgent plist, if you enable **Open at Login**;
- the menu-bar app's error log, `~/Library/Logs/aiu.log` (error messages only, no usage data
  or credentials: an unreadable login file is reported by line and column, never by quoting
  it);
- API keys you paste into the menu-bar app, in your login Keychain.

The helpers aiu runs (`gh`, `agy`, `grok`, `sqlite3`, and `security` for Keychain item dates)
run with a timeout, and without the API keys aiu itself reads from the environment
(`DEEPSEEK_API_KEY`, `MINIMAX_ADMIN_API_KEY`, `MOONSHOT_API_KEY`, `OPENROUTER_API_KEY`,
`SILICONFLOW_API_KEY`, `OPENCODE_GO_*`, `GH_TOKEN`, `GITHUB_TOKEN`).

### Keychain access

aiu reads Keychain items itself (with the macOS Security framework), not through the
`security` command. When macOS asks whether aiu may read, say, `Codex Auth`:

- **Always Allow** trusts aiu only, for that item. (Had aiu asked through `security`, the
  same click would let any program read the item through `security`, silently.)
- **Allow** lets it read once; you will be asked again at the next refresh.
- **Deny** leaves that provider showing an error.

Builds that aren't notarized (from source, or ad-hoc signed releases) are new programs to
macOS after every update, so it asks once more then. You can review or revoke access in
Keychain Access → the item → Access Control.

The only hosts aiu contacts, each only for the provider you have set up:

| Provider | Hosts |
|---|---|
| Claude | `api.anthropic.com` |
| ChatGPT / Codex | `chatgpt.com` |
| Gemini CLI | `cloudcode-pa.googleapis.com`, `oauth2.googleapis.com` (token renewal) |
| Cursor | `cursor.com` |
| GitHub Copilot | `api.github.com` |
| Google Antigravity | none directly — the `agy` CLI asks Google |
| Grok | `cli-chat-proxy.grok.com` (the `grok` CLI renews its own token) |
| OpenCode Go | `opencode.ai` |
| OpenRouter | `openrouter.ai` |
| DeepSeek | `api.deepseek.com` |
| Moonshot (Kimi) | `api.moonshot.ai` |
| SiliconFlow | `api.siliconflow.com` |
| MiniMax | `api.minimax.io` |

**Rate.** A terminal run asks each provider once (and not at all if the last numbers are
under a minute old); the menu-bar app refreshes every 5 minutes, when you open it (at most
once a minute), and when a limit resets, and leaves a provider alone for 15 minutes when it
says it's rate-limited or turns the login down.

## Caveats

What each provider's numbers come from, and whose login aiu uses for it:

| Provider | Source | Login used |
|---|---|---|
| Claude | private endpoint of Claude Code | Claude Code's OAuth token (read only, never renewed by aiu) |
| ChatGPT / Codex | private endpoint of the ChatGPT apps | Codex CLI's ChatGPT token |
| Gemini CLI | internal Google API (`v1internal`) | Gemini CLI's login, renewed in memory only with a configured OAuth client |
| Cursor | the cursor.com dashboard's own API | the Cursor app's token, sent as the dashboard's session cookie |
| GitHub Copilot | private endpoint of the Copilot editors | your `gh` login or `GH_TOKEN` |
| Google Antigravity | the `agy` CLI's own `usage` command | none directly |
| Grok | private endpoint of the Grok CLI | the Grok CLI's token (renewed by the Grok CLI) |
| OpenCode Go | documented API (dashboard scraping only if you set it up) | your Go API key |
| OpenRouter, DeepSeek, Moonshot, SiliconFlow | documented APIs | your API key |
| MiniMax | documented Admin API | your Admin Key |

- Private endpoints are undocumented and may change. When one does, aiu shows an error for
  that provider — never made-up numbers — and the rest keep working.
- Using a subscription login outside the provider's own apps may not be covered by its
  terms (see the note at the top). Turn off any provider you'd rather not query that way.
- The menu-bar app is macOS-only (macOS 11 or later). The CLI and `--line` work on macOS
  and Linux (see [Linux](#linux)).

## Uninstall

```sh
aiu --uninstall
```

removes everything aiu created: Open at Login (and stops the app it started), API keys you
pasted into the menu-bar app (from the Keychain), the cache, the log and the config file. It
never touches the logins of Claude Code, Codex, `gh` or the other tools. Then remove aiu
itself: `brew uninstall aiu` or `brew uninstall --cask ai-usage`, `cargo uninstall ai-usage`,
or move "AI Usage.app" to the Trash. If you granted aiu Keychain access to another tool's
login, you can take it back in Keychain Access (the item → Access Control).

## Security

Found a security problem? Please report it privately — see [SECURITY.md](SECURITY.md).

## Development

```bash
cargo test
cargo clippy --all-targets -- -D warnings
aiu --tray-preview menu.png --demo [--dark]   # render the menu to an image, with sample data
swift scripts/make-icon.swift assets/AppIcon.icns   # regenerate the app icon
```

### Releasing

Bump `version` in `Cargo.toml`, add the release to `CHANGELOG.md`, tag `vX.Y.Z` and push the
tag. The release workflow tests, checks the dependencies for known vulnerabilities
(`cargo audit`), builds the universal app and binaries with their license notices, and
publishes a GitHub release with `SHA256SUMS` and build attestations. Two
optional sets of repository secrets turn on more:

- **Developer ID signing and notarization** (no Gatekeeper prompt): `APPLE_CERTIFICATE_P12`
  (base64 of the exported certificate), `APPLE_CERTIFICATE_PASSWORD`,
  `APPLE_SIGNING_IDENTITY` (`Developer ID Application: …`), and an App Store Connect API key:
  `APPLE_API_KEY_P8`, `APPLE_API_KEY_ID`, `APPLE_API_ISSUER`. Cargo builds the app in a job that
  has no secrets. A separate job, which runs no Cargo, then signs and notarizes it with
  [`scripts/sign-macos.sh`](scripts/sign-macos.sh).
- **Homebrew:** `HOMEBREW_TAP_TOKEN`, a token that can push to `bktim/homebrew-tap`. The
  workflow renders [`packaging/homebrew`](packaging/homebrew) with the release's checksums
  and commits `Formula/aiu.rb` and `Casks/ai-usage.rb` to the tap.

Provider logos are from Simple Icons and Lobe Icons — see [`assets/logos`](assets/logos/README.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option. Unless you explicitly state otherwise, any
contribution intentionally submitted for inclusion in this work shall be dual licensed as
above, without any additional terms or conditions.
