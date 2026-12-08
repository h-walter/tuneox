#!/usr/bin/env python3
"""TuneOx ↔ rekordbox parity checklist runner.

Reads docs/parity/checklist.toml and reports each item as done / needs-qa /
partial / missing / manual. Exit code is 0 unless --strict, so CI can run it
on every push without blocking merges.

    python3 scripts/parity_check.py                 # static checks, markdown report
    python3 scripts/parity_check.py --run           # also run cargo + bun tests
    python3 scripts/parity_check.py --area Cues --id C01
    python3 scripts/parity_check.py --json          # machine-readable
    python3 scripts/parity_check.py --self-test     # check the runner itself

Command presence is read from the source (registry![…] + `const NAME`) so no
build is needed; --cli PATH uses `tuneox commands --json` instead.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CHECKLIST = ROOT / "docs/parity/checklist.toml"
COMMANDS_SRC = ROOT / "crates/tuneox-commands/src"
DESKTOP_SRC = ROOT / "apps/desktop/src"
SKIP_DIRS = {"target", "node_modules", ".git", "dist"}


# ── sources of truth ──────────────────────────────────────────────────────────

def walk(path: Path, suffixes: tuple[str, ...]):
    if path.is_file():
        yield path
        return
    for dirpath, dirnames, filenames in os.walk(path):
        dirnames[:] = [d for d in dirnames if d not in SKIP_DIRS]
        for f in filenames:
            if f.endswith(suffixes):
                yield Path(dirpath) / f


def registered_commands(src: Path = COMMANDS_SRC) -> set[str]:
    """Command names whose type is listed in registry![…]."""
    text = {p: p.read_text() for p in walk(src, (".rs",))}
    joined = "\n".join(text.values())
    m = re.search(r"registry!\[(.*?)\]", joined, re.S)
    listed = set(re.findall(r"\b([A-Z]\w*)\b", m.group(1))) if m else set()
    names = {}
    for t in text.values():
        # `impl Command for X { const NAME: &'static str = "x"; … }`
        for ty, name in re.findall(r"impl\s+Command\s+for\s+(\w+)\s*\{.*?const\s+NAME\s*:\s*&'static\s+str\s*=\s*\"(\w+)\"", t, re.S):
            names[ty] = name
        # helper macros such as `deck_command!(DeckLoopIn, "deck_loop_in", …)`
        for ty, name in re.findall(r"\b\w+!\(\s*([A-Z]\w*)\s*,\s*\"(\w+)\"", t):
            names.setdefault(ty, name)
    return {names[t] for t in listed if t in names}


def cli_commands(cli: str) -> set[str]:
    out = subprocess.run([cli, "commands", "--json"], capture_output=True, text=True, check=True).stdout
    data = json.loads(out)
    items = data if isinstance(data, list) else data.get("commands", [])
    return {c["name"] for c in items}


def rust_tests() -> set[str]:
    names = set()
    for p in walk(ROOT / "crates", (".rs",)):
        names |= set(re.findall(r"#\[(?:tokio::)?test[^\]]*\]\s*(?:#\[[^\]]*\]\s*)*(?:async\s+)?fn\s+(\w+)", p.read_text()))
    for p in walk(ROOT / "apps", (".rs",)):
        names |= set(re.findall(r"#\[(?:tokio::)?test[^\]]*\]\s*(?:#\[[^\]]*\]\s*)*(?:async\s+)?fn\s+(\w+)", p.read_text()))
    return names


def bun_tests() -> list[str]:
    titles = []
    for p in walk(DESKTOP_SRC, (".test.ts", ".test.tsx")):
        titles += re.findall(r"\b(?:test|it)\(\s*(['\"`])(.*?)\1", p.read_text())
    return [t for _, t in titles]


def desktop_text() -> str:
    return "\n".join(p.read_text() for p in walk(DESKTOP_SRC, (".ts", ".tsx")))


def grep(path: str, pattern: str) -> bool:
    rx = re.compile(pattern)
    target = ROOT / path
    if not target.exists():
        return False
    for p in walk(target, (".rs", ".ts", ".tsx", ".sql", ".md", ".toml", ".json", ".css")):
        try:
            if rx.search(p.read_text(errors="ignore")):
                return True
        except OSError:
            continue
    return False


def run_cargo_tests() -> dict[str, bool]:
    proc = subprocess.run(["cargo", "test", "--workspace", "--no-fail-fast"], cwd=ROOT, capture_output=True, text=True)
    results = {}
    for name, outcome in re.findall(r"^test (?:\S+::)?(\w+) \.\.\. (ok|FAILED|ignored)", proc.stdout, re.M):
        results[name] = outcome == "ok"
    if not results:
        print("warning: cargo test produced no results:\n" + proc.stderr[-2000:], file=sys.stderr)
    return results


def run_bun_tests() -> dict[str, bool]:
    """Failed test titles -> False. Without a TTY bun prints only failures, so
    a title not listed passed; a crash with no failure lines fails everything."""
    proc = subprocess.run(["bun", "test"], cwd=ROOT / "apps/desktop", capture_output=True, text=True)
    out = proc.stdout + proc.stderr
    failed = {t: False for t in re.findall(r"^\(fail\) (.+?)(?: \[[\d.]+m?s\])?$", out, re.M)}
    if proc.returncode != 0 and not failed:
        failed["*"] = False
    return failed


# ── evaluation ────────────────────────────────────────────────────────────────

def evaluate(item: dict, ctx: dict) -> dict:
    checks = []  # (kind, label, ok)
    for c in item.get("commands", []):
        checks.append(("command", c, c in ctx["commands"]))
    for c in item.get("ui", []):
        checks.append(("ui", c, f'"{c}"' in ctx["desktop"] or f"'{c}'" in ctx["desktop"]))
    for t in item.get("tests", []):
        ok = t in ctx["rust_tests"]
        if ok and ctx["cargo_results"] is not None:
            ok = ctx["cargo_results"].get(t, False)
        checks.append(("test", t, ok))
    for t in item.get("bun_tests", []):
        matches = [title for title in ctx["bun_tests"] if t in title]
        ok = bool(matches)
        if ok and ctx["bun_results"] is not None:
            ok = "*" not in ctx["bun_results"] and not any(t in title for title in ctx["bun_results"])
        checks.append(("bun_test", t, ok))
    for g in item.get("grep", []):
        checks.append(("grep", f'{g["path"]} ~ /{g["pattern"]}/', grep(g["path"], g["pattern"])))
    for g in item.get("absent", []):
        checks.append(("absent", f'{g["path"]} !~ /{g["pattern"]}/', not grep(g["path"], g["pattern"])))

    manual = item.get("manual", [])
    verified = item.get("verified", {})
    manual_left = [m for m in manual if m not in verified]

    passed = sum(ok for *_, ok in checks)
    if not checks:
        status = "done" if manual and not manual_left else "manual"
    elif passed == len(checks):
        status = "needs-qa" if manual_left else "done"
    elif passed == 0:
        status = "missing"
    else:
        status = "partial"
    return {
        "id": item["id"],
        "area": item["area"],
        "feature": item["feature"],
        "priority": item.get("priority", ""),
        "status": status,
        "passed": passed,
        "total": len(checks),
        "failing": [f"{k}: {label}" for k, label, ok in checks if not ok],
        "manual_left": manual_left,
    }


ICON = {"done": "✅", "needs-qa": "🟡", "partial": "🟠", "missing": "❌", "manual": "📝"}
ORDER = ["done", "needs-qa", "partial", "missing", "manual"]


def markdown(results: list[dict]) -> str:
    counts = {s: sum(r["status"] == s for r in results) for s in ORDER}
    lines = ["# Parity checklist report", ""]
    lines.append(" · ".join(f"{ICON[s]} {s} **{counts[s]}**" for s in ORDER) + f" · total **{len(results)}**")
    lines.append("")
    by_pri = {}
    for r in results:
        by_pri.setdefault(r["priority"], []).append(r)
    lines.append("| Priority | " + " | ".join(ORDER) + " |")
    lines.append("| --- | " + " | ".join("---:" for _ in ORDER) + " |")
    for p in sorted(by_pri):
        rs = by_pri[p]
        lines.append(f"| {p} | " + " | ".join(str(sum(r['status'] == s for r in rs)) for s in ORDER) + " |")
    area = None
    for r in results:
        if r["area"] != area:
            area = r["area"]
            lines += ["", f"## {area}", "", "| | ID | Pri | Feature | Checks | Still needed |", "| --- | --- | --- | --- | --- | --- |"]
        need = "; ".join(r["failing"][:4] + [f"manual: {m}" for m in r["manual_left"][:2]])
        if len(r["failing"]) > 4:
            need += f"; +{len(r['failing']) - 4} more"
        need = need.replace("|", "\\|")
        lines.append(f"| {ICON[r['status']]} | {r['id']} | {r['priority']} | {r['feature']} | {r['passed']}/{r['total']} | {need} |")
    return "\n".join(lines) + "\n"


def load(path: Path = CHECKLIST) -> list[dict]:
    items = tomllib.loads(path.read_text())["item"]
    seen = set()
    for it in items:
        for key in ("id", "area", "feature"):
            if key not in it:
                raise SystemExit(f"checklist item missing {key!r}: {it}")
        if it["id"] in seen:
            raise SystemExit(f"duplicate checklist id {it['id']}")
        seen.add(it["id"])
        unknown = set(it) - {"id", "area", "feature", "rekordbox", "priority", "commands", "ui", "tests", "bun_tests", "grep", "absent", "manual", "verified", "notes"}
        if unknown:
            raise SystemExit(f"{it['id']}: unknown keys {sorted(unknown)}")
        for m in it.get("verified", {}):
            if m not in it.get("manual", []):
                raise SystemExit(f"{it['id']}: verified entry doesn't match a manual check: {m!r}")
    return items


def self_test() -> None:
    ctx = {"commands": {"a"}, "desktop": '"a"', "rust_tests": {"t"}, "cargo_results": None, "bun_tests": ["x y"], "bun_results": None}
    assert evaluate({"id": "1", "area": "A", "feature": "f", "commands": ["a"], "tests": ["t"]}, ctx)["status"] == "done"
    assert evaluate({"id": "2", "area": "A", "feature": "f", "commands": ["a", "b"]}, ctx)["status"] == "partial"
    assert evaluate({"id": "3", "area": "A", "feature": "f", "commands": ["b"]}, ctx)["status"] == "missing"
    assert evaluate({"id": "4", "area": "A", "feature": "f", "commands": ["a"], "manual": ["m"]}, ctx)["status"] == "needs-qa"
    assert evaluate({"id": "5", "area": "A", "feature": "f", "manual": ["m"], "verified": {"m": "x"}}, ctx)["status"] == "done"
    assert evaluate({"id": "6", "area": "A", "feature": "f", "manual": ["m"]}, ctx)["status"] == "manual"
    assert evaluate({"id": "7", "area": "A", "feature": "f", "ui": ["a"], "bun_tests": ["x"]}, ctx)["status"] == "done"
    ctx["bun_results"] = {}
    assert evaluate({"id": "9", "area": "A", "feature": "f", "bun_tests": ["x"]}, ctx)["status"] == "done"
    ctx["bun_results"] = {"x y": False}
    assert evaluate({"id": "10", "area": "A", "feature": "f", "bun_tests": ["x"]}, ctx)["status"] == "missing"
    ctx["cargo_results"] = {"t": False}
    assert evaluate({"id": "8", "area": "A", "feature": "f", "tests": ["t"]}, ctx)["status"] == "missing"
    # the real sources parse and the real registry is non-empty
    cmds = registered_commands()
    assert {"deck_load", "deck_loop_in"} <= cmds, "registry parse failed (impl or macro form)"
    assert "hot_cues_jump_and_play" in rust_tests(), "rust test scan failed"
    load()
    print("self-test ok")


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--run", action="store_true", help="run cargo test and bun test, use real pass/fail")
    ap.add_argument("--cli", help="path to a built `tuneox` binary; read commands from `commands --json`")
    ap.add_argument("--area", action="append", help="only these areas (repeatable)")
    ap.add_argument("--id", action="append", help="only these ids (repeatable)")
    ap.add_argument("--status", action="append", choices=ORDER, help="only items with this status")
    ap.add_argument("--json", action="store_true", help="print JSON instead of markdown")
    ap.add_argument("--out", help="also write the markdown report here")
    ap.add_argument("--strict", action="store_true", help="exit 1 if any P0 item isn't done")
    ap.add_argument("--self-test", action="store_true")
    args = ap.parse_args()

    if args.self_test:
        self_test()
        return 0

    items = load()
    ctx = {
        "commands": cli_commands(args.cli) if args.cli else registered_commands(),
        "desktop": desktop_text(),
        "rust_tests": rust_tests(),
        "bun_tests": bun_tests(),
        "cargo_results": run_cargo_tests() if args.run else None,
        "bun_results": run_bun_tests() if args.run else None,
    }
    results = [evaluate(it, ctx) for it in items
               if (not args.area or it["area"] in args.area) and (not args.id or it["id"] in args.id)]
    if args.status:
        results = [r for r in results if r["status"] in args.status]

    # Commands in the registry that no checklist item claims: the checklist is missing coverage.
    claimed = {c for it in items for c in it.get("commands", [])}
    unclaimed = sorted(ctx["commands"] - claimed)

    if args.json:
        print(json.dumps({"results": results, "unclaimed_commands": unclaimed}, indent=2, ensure_ascii=False))
    else:
        md = markdown(results)
        if unclaimed:
            md += "\n## Commands not covered by any checklist item\n\n" + ", ".join(f"`{c}`" for c in unclaimed) + "\n"
        print(md)
        if args.out:
            Path(args.out).write_text(md)
        summary = os.environ.get("GITHUB_STEP_SUMMARY")
        if summary:
            with open(summary, "a") as f:
                f.write(md)

    if args.strict and any(r["priority"] == "P0" and r["status"] != "done" for r in results):
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
