#!/usr/bin/env python3
"""Renders a Homebrew template in packaging/homebrew with a release's version and checksums.

    python3 -I scripts/render-homebrew.py <version> <SHA256SUMS> <template> > <output>
    python3 -I scripts/render-homebrew.py --self-test

Fails (and prints nothing) if a checksum the template needs is not in SHA256SUMS. Comment
lines are left as they are and are not checked: the templates' headers name the
placeholders.
"""

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TEMPLATES = ROOT / "packaging/homebrew"


def assets(version: str) -> dict[str, str]:
    """Checksum placeholder -> release file it stands for."""
    return {
        "@SHA_MACOS@": f"aiu-v{version}-macos-universal.tar.gz",
        "@SHA_LINUX@": f"aiu-v{version}-linux-x86_64.tar.gz",
        "@SHA_LINUX_ARM@": f"aiu-v{version}-linux-arm64.tar.gz",
        "@SHA_APP@": f"AI-Usage-{version}-macos.zip",
    }


def parse_sums(text: str) -> dict[str, str]:
    sums = {}
    for line in text.splitlines():
        m = re.fullmatch(r"([0-9a-f]{64}) [ *]?(\S+)", line.strip())
        if m:
            sums[m.group(2)] = m.group(1)
    return sums


def render(template: str, version: str, sums: dict[str, str]) -> str:
    if not re.fullmatch(r"\d+\.\d+\.\d+(-[0-9A-Za-z.]+)?", version):
        raise ValueError(f"not a release version: {version!r}")
    out = []
    for line in template.splitlines(keepends=True):
        if line.lstrip().startswith("#"):
            out.append(line)
            continue
        line = line.replace("@VERSION@", version)
        for placeholder, asset in assets(version).items():
            if placeholder in line:
                if asset not in sums:
                    raise ValueError(f"no checksum for {asset} in SHA256SUMS")
                line = line.replace(placeholder, sums[asset])
        if re.search(r"@[A-Z_]+@", line) or 'sha256 ""' in line:
            raise ValueError(f"unfilled placeholder: {line.strip()}")
        out.append(line)
    return "".join(out)


def self_test() -> None:
    v = "1.2.3"
    sums_text = "".join(f"{i:064x}  {a}\n" for i, a in enumerate(assets(v).values(), 1))
    sums = parse_sums(sums_text)
    assert len(sums) == 4, sums
    formula = render((TEMPLATES / "aiu.rb").read_text(), v, sums)
    cask = render((TEMPLATES / "ai-usage.rb").read_text(), v, sums)
    for name, hexsum in sums.items():
        if name.startswith("aiu-"):
            assert hexsum in formula and name in formula, name
    assert sums["AI-Usage-1.2.3-macos.zip"] in cask
    assert "linux-arm64.tar.gz" in formula
    # The headers mention the placeholders and stay as they are.
    assert formula.startswith((TEMPLATES / "aiu.rb").read_text().splitlines()[0])
    without_arm = {k: s for k, s in sums.items() if "linux-arm64" not in k}
    try:
        render((TEMPLATES / "aiu.rb").read_text(), v, without_arm)
    except ValueError as e:
        assert "linux-arm64" in str(e), e
    else:
        raise AssertionError("rendered without the arm64 checksum")
    try:
        render('  sha256 "@SHA_NEW@"\n', v, sums)
    except ValueError:
        pass
    else:
        raise AssertionError("left an unknown placeholder")
    print("self-test passed")


def main() -> int:
    args = sys.argv[1:]
    if args == ["--self-test"]:
        self_test()
        return 0
    if len(args) != 3:
        print(__doc__.strip(), file=sys.stderr)
        return 2
    version, sums_path, template = args
    try:
        text = render(Path(template).read_text(), version, parse_sums(Path(sums_path).read_text()))
    except (OSError, ValueError) as e:
        print(f"error: {e}", file=sys.stderr)
        return 1
    sys.stdout.write(text)
    return 0


if __name__ == "__main__":
    sys.exit(main())
