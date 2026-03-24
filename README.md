# ai-usage

Rust CLI that shows remaining AI usage limits for ChatGPT/Codex and GitHub Copilot.

```
  ChatGPT / Codex  (Plus)
    Session    5h     ██░░░░░░░░░░░░░░░░░░   8%  resets in 34m
    Weekly     7d    ██████████████░░░░░░  70%  resets in 1d 21h

  GitHub Copilot  (Individual)
    Premium Reqs   ████████░░░░░░░░░░░░  41%  123 / 300  resets 2026-04-01
```

## Setup

### ChatGPT / Codex

Requires the [Codex CLI](https://github.com/openai/codex) to be installed and authenticated:

```bash
codex login
```

Reads credentials from `~/.codex/auth.json` (or `$CODEX_HOME/auth.json`).

### GitHub Copilot

Requires the [GitHub CLI](https://cli.github.com):

```bash
gh auth login
```

Or set `GITHUB_TOKEN` / `GH_TOKEN` env var. Both providers are optional — the tool shows whatever is configured.

## Install

```bash
git clone https://github.com/your-username/ai-usage
cd ai-usage
cargo install --path .
```

Make sure `~/.cargo/bin` is in your PATH.
