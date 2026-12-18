#!/usr/bin/env python3
"""Writes the license notices of every crate compiled into aiu, for the release archives.

    python3 -I scripts/third-party-licenses.py <target-triple>... > THIRD-PARTY-LICENSES.txt

Only crates that end up in the binary for the given targets: normal dependencies,
followed transitively; build scripts, proc macros and dev-dependencies are left out.
Each crate's own LICENSE / COPYING / NOTICE files are included verbatim.
"""

import json
import pathlib
import subprocess
import sys

LICENSE_PREFIXES = ("license", "licence", "copying", "notice", "copyright")


def shipped(targets):
    """Packages compiled into the binary for any of `targets`, by id."""
    ids, all_packages = set(), {}
    for target in targets:
        out = subprocess.run(
            ["cargo", "metadata", "--format-version", "1", "--locked",
             "--filter-platform", target],
            check=True, capture_output=True, text=True,
        ).stdout
        meta = json.loads(out)
        packages = {p["id"]: p for p in meta["packages"]}
        nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
        todo, seen = [meta["resolve"]["root"]], set()
        while todo:
            node = nodes[todo.pop()]
            for dep in node["deps"]:
                if not any(k["kind"] is None for k in dep["dep_kinds"]):
                    continue  # build or dev dependency only
                pkg = packages[dep["pkg"]]
                if any("proc-macro" in t["kind"] for t in pkg["targets"]):
                    continue  # runs in the compiler, not shipped
                if dep["pkg"] not in seen:
                    seen.add(dep["pkg"])
                    ids.add(dep["pkg"])
                    todo.append(dep["pkg"])
        all_packages.update(packages)
    return {i: all_packages[i] for i in ids}


def main():
    targets = sys.argv[1:]
    if not targets:
        sys.exit(__doc__)
    pkgs = sorted(shipped(targets).values(), key=lambda p: (p["name"], p["version"]))
    print("aiu includes the following third-party software.\n")
    for p in pkgs:
        print(f"  {p['name']} {p['version']} — {p.get('license') or 'see below'}")
    for p in pkgs:
        print("\n" + "=" * 78)
        print(f"{p['name']} {p['version']}")
        print(f"License: {p.get('license') or 'see below'}")
        if p.get("repository"):
            print(f"Source: {p['repository']}")
        print("=" * 78)
        root = pathlib.Path(p["manifest_path"]).parent
        files = sorted(
            f for f in root.iterdir()
            if f.is_file() and f.name.lower().startswith(LICENSE_PREFIXES)
        )
        if p.get("license_file"):
            extra = root / p["license_file"]
            if extra.is_file() and extra not in files:
                files.append(extra)
        if not files:
            print(f"\n(No license file in the crate; it is licensed {p.get('license')}.)")
        for f in files:
            print(f"\n--- {f.name} ---\n")
            print(f.read_text(errors="replace").rstrip())


if __name__ == "__main__":
    main()
