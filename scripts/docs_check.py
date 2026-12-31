#!/usr/bin/env python3
"""Fails when the docs point at things that aren't in the repo.

Checks every tracked Markdown file for broken relative links, headings and
repo paths, that each crate is in CLAUDE.md's map and the architecture doc,
and that `tuneox <subcommand>` lines in code blocks name real subcommands or
commands. Whether the prose is still true is for people to check.

    python3 scripts/docs_check.py
"""

import re
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from parity_check import ROOT, registered_commands

LINK = re.compile(r"\]\(([^)\s]+)\)")
REPO_PATH = re.compile(r"`((?:crates|apps|docs|research|scripts|\.github)/[\w./-]+)`")
FENCE = re.compile(r"^```.*?^```", re.S | re.M)
# Dated snapshots, and paths a doc names because they don't exist (yet).
SKIP_PATHS = {"docs/mcp-tools.md", "apps/desktop/src/components/PadEditor.tsx"}


def anchors(text: str) -> set[str]:
    heads = re.findall(r"^#+ (.+)$", FENCE.sub("", text), re.M)
    return {re.sub(r"[^\w\- ]", "", h.lower()).strip().replace(" ", "-") for h in heads}


def subcommands() -> set[str]:
    src = (ROOT / "apps/cli/src/main.rs").read_text()
    body = re.search(r"enum Cmd \{(.*?)^\}", src, re.S | re.M)
    names = re.findall(r"^    ([A-Z]\w*)", body.group(1), re.M) if body else []
    return {re.sub(r"(?<!^)([A-Z])", r"-\1", n).lower() for n in names} | {"help"}


def main() -> int:
    errors = []
    out = subprocess.run(["git", "ls-files", "-co", "--exclude-standard", "*.md"], cwd=ROOT, capture_output=True, text=True, check=True).stdout
    known, commands = subcommands(), registered_commands()
    assert "import-rekordbox" in known and "export_usb" in commands, "docs_check can't read the CLI or the registry"
    for name in out.split():
        path = ROOT / name
        if not path.exists():
            continue
        text = path.read_text()
        for link in LINK.findall(FENCE.sub("", text)):
            if re.match(r"[a-z]+:", link):
                continue
            file, _, anchor = link.partition("#")
            target = (path.parent / file).resolve() if file else path
            if not target.exists():
                errors.append(f"{name}: broken link {link}")
            elif anchor and target.suffix == ".md" and anchor not in anchors(target.read_text()):
                errors.append(f"{name}: no heading for {link}")
        if not name.startswith("docs/audits/"):
            for p in set(REPO_PATH.findall(text)) - SKIP_PATHS:
                if not (ROOT / p).exists():
                    errors.append(f"{name}: {p} doesn't exist")
        for block in FENCE.findall(text):
            for sub, arg in re.findall(r"^(?:cargo run -p tuneox-cli --|tuneox)(?: --library \S+)? ([a-z][\w-]*)(?: (\w+))?", block, re.M):
                if sub not in known:
                    errors.append(f"{name}: `tuneox {sub}` isn't a subcommand")
                elif sub == "run" and arg not in commands:
                    errors.append(f"{name}: `tuneox run {arg}` isn't a command")
    for doc in ("CLAUDE.md", "docs/architecture.md"):
        text = (ROOT / doc).read_text()
        for crate in sorted((ROOT / "crates").iterdir()):
            if (crate / "Cargo.toml").exists() and crate.name not in text:
                errors.append(f"{doc}: {crate.name} is missing")
    print("\n".join(errors) or "docs: ok")
    return bool(errors)


if __name__ == "__main__":
    sys.exit(main())
