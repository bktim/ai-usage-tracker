# Repository Guidelines

## Stack

- Rust CLI (`aiu`) with 12 AI usage providers and a macOS menu-bar app (`src/tray/`, compiled on `target_os = "macos"`).
- Minimum Supported Rust Version (MSRV): 1.92 (checked in CI on `macos-latest`).
- Public repository: never commit personal usage data, tokens, or credentials.

## Commands

Run all checks before opening a PR (matches `.github/workflows/ci.yml`):

```sh
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
python3 -I scripts/check-release-isolation.py --self-test
python3 -I scripts/check-release-isolation.py
python3 -I scripts/render-homebrew.py --self-test
```

On constrained hosts (e.g. the agent server), pass `-j 2` to `cargo` commands.

On macOS, `cargo test --locked` also compiles and runs the menu-bar tests in `src/tray/`. On Linux, `src/tray/` is gated behind `#[cfg(target_os = "macos")]` and verified in CI on `macos-latest`.
