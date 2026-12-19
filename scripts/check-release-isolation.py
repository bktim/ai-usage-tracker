#!/usr/bin/env python3
"""Checks that no Cargo invocation in the release can reach Apple signing material.

Cargo runs third-party build scripts, so:
- no release job may both run Cargo (or the scripts that call it) and see Apple secrets,
- scripts/sign-macos.sh, which signs and notarizes, must not run Cargo,
- scripts/bundle-macos.sh must run Cargo and the license generator with Apple variables removed.

    python3 -I scripts/check-release-isolation.py [--self-test]
"""

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# Anything that runs Cargo, and so third-party build scripts.
BUILD = re.compile(r"\bcargo\b|bundle-macos\.sh|third-party-licenses\.py|rust-toolchain")
# Anything that hands a job Apple signing material.
SIGNING = re.compile(r"secrets\.APPLE_|APPLE_API_KEY_PATH|security import|sign-macos\.sh")


def jobs(workflow: str) -> dict[str, str]:
    """Splits a workflow into its jobs' text, keyed by job id (two-space indented keys)."""
    out: dict[str, str] = {}
    name = None
    in_jobs = False
    for line in workflow.splitlines():
        if re.match(r"^\S", line):
            in_jobs = line.startswith("jobs:")
            name = None
            continue
        m = re.match(r"^  ([\w-]+):\s*$", line)
        if in_jobs and m:
            name = m.group(1)
            out[name] = ""
        elif name and not line.strip().startswith("#"):
            out[name] += line + "\n"
    return out


def code_lines(script: str) -> list[str]:
    return [l.strip() for l in script.splitlines() if l.strip() and not l.strip().startswith("#")]


def check(workflow: str, sign: str, bundle: str) -> list[str]:
    errors = []
    all_jobs = jobs(workflow)
    building = {n for n, body in all_jobs.items() if BUILD.search(body)}
    signing = {n for n, body in all_jobs.items() if SIGNING.search(body)}
    for name in sorted(building & signing):
        errors.append(f"release job '{name}' runs Cargo and can see Apple signing material")
    if not building or not signing:
        errors.append("expected separate build and signing jobs in the release workflow")
    for line in code_lines(sign):
        if BUILD.search(line):
            errors.append(f"sign-macos.sh must not run Cargo: {line}")
    for line in code_lines(bundle):
        if re.match(r"^(cargo|python3?)\b", line):
            errors.append(f"bundle-macos.sh runs this with Apple variables set: {line}")
    return errors


def self_test() -> None:
    bundle_ok = "without_apple_env cargo build\n"
    sign_ok = "codesign --sign - app\n"
    good = (
        "on: push\njobs:\n  build:\n    steps:\n      - run: cargo build\n"
        "  sign:\n    env:\n      X: ${{ secrets.APPLE_API_KEY_P8 }}\n"
        "    steps:\n      - run: scripts/sign-macos.sh app\n"
    )
    assert check(good, sign_ok, bundle_ok) == [], check(good, sign_ok, bundle_ok)
    mixed = (
        "jobs:\n  macos:\n    env:\n      P: ${{ secrets.APPLE_CERTIFICATE_P12 }}\n"
        "    steps:\n      - run: scripts/bundle-macos.sh --universal\n"
    )
    assert any("'macos'" in e for e in check(mixed, sign_ok, bundle_ok))
    assert check(good, "cargo build\n", bundle_ok)
    assert check(good, sign_ok, "  cargo build --release\n")
    assert check(good, sign_ok, "python3 -I scripts/third-party-licenses.py\n")
    print("self-test passed")


def main() -> int:
    if sys.argv[1:] == ["--self-test"]:
        self_test()
        return 0
    errors = check(
        (ROOT / ".github/workflows/release.yml").read_text(),
        (ROOT / "scripts/sign-macos.sh").read_text(),
        (ROOT / "scripts/bundle-macos.sh").read_text(),
    )
    for e in errors:
        print(f"error: {e}", file=sys.stderr)
    if not errors:
        print("release isolation ok")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
