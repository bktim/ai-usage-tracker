# AGENTS.md

Rust CLI (`ai-usage`) that shows remaining AI usage limits for ChatGPT/Codex and GitHub Copilot.

## System packages (Linux)

`reqwest` uses native TLS, so building on Linux needs OpenSSL headers and `pkg-config`:

```sh
sudo apt-get install -y pkg-config libssl-dev
```

## Commands

```sh
cargo build                                   # build
cargo fmt --check                             # format check
cargo clippy --all-targets -- -D warnings     # lint
cargo test                                    # tests
```

CI (`.github/workflows/ci.yml`) runs fmt, clippy and tests on `ubuntu-latest` for pushes to `main` and all PRs.
