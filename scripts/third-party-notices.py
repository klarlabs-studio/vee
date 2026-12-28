#!/usr/bin/env python3
"""Write THIRD-PARTY-NOTICES.txt: what is built into Vee, with its licences.

Usage: scripts/third-party-notices.py [--check]

--check changes nothing and fails when the file does not match the locked
packages. Both fail when a package has a licence that about.toml (Rust) or
WEB_LICENCES (web page) does not accept.

Needs cargo-about (scripts/install-pinned-tool.sh cargo-about) and the web
packages (npm ci in web/).
"""

import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
NOTICES = ROOT / "THIRD-PARTY-NOTICES.txt"
WEB_LICENCES = {"MIT", "ISC", "BSD-2-Clause", "BSD-3-Clause", "Apache-2.0"}
LINE = "=" * 80
Notice = tuple[str, str, list[str]]  # licence, text, packages
HEADER = """Third-party notices

Vee is licensed under the Apache License 2.0; see LICENSE. The packages below
are built into the vee program or used to build its web page. Each comes with
its licence.

Written by scripts/third-party-notices.py. Do not edit.
"""


def run(*command: str) -> str:
    result = subprocess.run(command, cwd=ROOT, capture_output=True, text=True)
    if result.returncode:
        sys.exit(f"{' '.join(command[:3])} failed:\n{result.stderr or result.stdout}")
    return result.stdout


TERMS = ("licen", "copying", "unlicen")


def licence_files(folder: Path, names: tuple[str, ...] = (*TERMS, "copyright", "notice")) -> list[Path]:
    """The files of a package whose name starts with one of `names`."""
    return sorted(path for path in folder.iterdir() if path.is_file() and path.name.lower().startswith(names))


def rust_notices() -> list[Notice]:
    """What the crates in the released programs ask to be passed on."""
    run("cargo", "fetch", "--locked")
    metadata = json.loads(run("cargo", "metadata", "--locked", "--offline", "--format-version", "1"))
    packages = {(package["name"], package["version"]): package for package in metadata["packages"]}
    # Offline, so that no service on the network changes the texts.
    report = json.loads(
        run("cargo", "about", "generate", "--frozen", "--fail", "--format", "json", "-m", "crates/vee-cli/Cargo.toml")
    )
    by_text: dict[tuple[str, str], set[str]] = {}
    for licence in report["licenses"]:
        for used in licence["used_by"]:
            package = packages[used["crate"]["name"], used["crate"]["version"]]
            if package["id"] in metadata["workspace_members"]:  # Vee's own
                continue
            name = f"{package['name']} {package['version']}"
            texts = [(licence["id"], licence["text"])]
            # Without a source the text is a template without a copyright line.
            # What the package itself says about copyright goes along then.
            if licence.get("source_path") is None:
                own = licence_files(Path(package["manifest_path"]).parent)
                authors = ", ".join(author.split(" <")[0] for author in package["authors"])
                origin = f"From {package['repository'] or package['name']}" + (f" by {authors}" if authors else "")
                origin += ". Its own licence files follow under the same name." if own else ". It names no copyright holder."
                text = re.sub(r"(?m)^Copyright .*<.*\n+", "", licence["text"])
                texts = [(licence["id"], f"{origin}\n\n{text}")]
            else:
                own = licence_files(Path(package["manifest_path"]).parent, ("notice",))
            texts += [(package["license"], path.read_text()) for path in own]
            for key in texts:
                by_text.setdefault(key, set()).add(name)
    return [(licence, text, sorted(names)) for (licence, text), names in by_text.items()]


def web_notices() -> list[Notice]:
    """The same for the packages the web page is built from."""
    lock = json.loads((ROOT / "web/package-lock.json").read_text())
    by_text: dict[tuple[str, str], list[str]] = {}
    for place, package in lock["packages"].items():
        if not place or package.get("dev"):
            continue
        name = f"{place.split('node_modules/')[-1]} {package['version']}"
        licence = package.get("license", "none")
        if licence not in WEB_LICENCES:
            sys.exit(f"{name} (web) has the licence {licence}, which nobody has accepted")
        folder = ROOT / "web" / place
        texts = licence_files(folder) if folder.is_dir() else []
        if not any(path.name.lower().startswith(TERMS) for path in texts):
            sys.exit(f"{name} (web) has no licence file in {folder}; run npm ci in web/")
        for path in texts:
            by_text.setdefault((licence, path.read_text()), []).append(name)
    return [(licence, text, sorted(names)) for (licence, text), names in by_text.items()]


def render() -> str:
    parts = [HEADER]
    for title, notices in (("Rust packages", rust_notices()), ("Web packages", web_notices())):
        parts.append(f"\n{LINE}\n{title}\n")
        for licence, text, packages in sorted(notices, key=lambda notice: (notice[0], notice[2])):
            lines = "\n".join(line.rstrip() for line in text.splitlines()).strip("\n")
            parts.append(f"{LINE}\n{licence}\n\n" + "".join(f"  {name}\n" for name in packages) + f"\n{lines}\n\n")
    return "".join(parts).rstrip("\n") + "\n"


def main() -> int:
    if sys.argv[1:] not in ([], ["--check"]):
        print(__doc__, file=sys.stderr)
        return 2
    text = render()
    if not sys.argv[1:]:
        NOTICES.write_text(text)
        return 0
    if not NOTICES.exists() or NOTICES.read_text() != text:
        print(
            "THIRD-PARTY-NOTICES.txt does not match the locked packages; run scripts/third-party-notices.py and commit it",
            file=sys.stderr,
        )
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
