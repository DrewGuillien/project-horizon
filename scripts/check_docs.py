#!/usr/bin/env python3
"""Lightweight cross-platform docs consistency check.

Checks root living docs and docs/*.md for:
1. Unique ADR-### identifiers across ADR definitions.
2. Valid local relative markdown links (ignores http/https/mailto/file/#anchor).
"""

from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parent.parent
LINK_RE = re.compile(r"\[[^\]]*\]\(([^)]+)\)")
ADR_DEF_RE = re.compile(r"^\s*-\s+\*\*(ADR-\d+)\b", re.MULTILINE)


def doc_files() -> list[Path]:
    files = [
        ROOT / "AGENTS.md",
        ROOT / "DESIGN_SPEC.md",
        ROOT / "GLOSSARY.md",
    ]
    docs_dir = ROOT / "docs"
    if docs_dir.is_dir():
        files.extend(sorted(docs_dir.glob("*.md")))
    return [f for f in files if f.is_file()]


def check_file_links(path: Path) -> list[str]:
    errors: list[str] = []
    text = path.read_text(encoding="utf-8")
    for raw_target in LINK_RE.findall(text):
        target = raw_target.strip()
        if not target or target.startswith(("#", "http://", "https://", "mailto:", "file://")):
            continue
        target_path = target.split("#", 1)[0]
        if not target_path:
            continue
        resolved = (path.parent / target_path).resolve()
        if not resolved.exists():
            rel = path.relative_to(ROOT)
            errors.append(f"{rel}: broken relative link -> {raw_target}")
    return errors


def check_unique_adrs(files: list[Path]) -> list[str]:
    seen: dict[str, Path] = {}
    errors: list[str] = []
    for path in files:
        text = path.read_text(encoding="utf-8")
        for adr_id in ADR_DEF_RE.findall(text):
            if adr_id in seen:
                errors.append(
                    f"Duplicate {adr_id}: defined in {seen[adr_id].relative_to(ROOT)} and {path.relative_to(ROOT)}"
                )
            else:
                seen[adr_id] = path
    return errors


def main() -> int:
    files = doc_files()
    if not files:
        print("No documentation files found.", file=sys.stderr)
        return 1

    errors: list[str] = []
    for path in files:
        errors.extend(check_file_links(path))
    errors.extend(check_unique_adrs(files))

    if errors:
        print("Docs check failed:", file=sys.stderr)
        for err in errors:
            print(f"  - {err}", file=sys.stderr)
        return 1

    print(f"Docs check passed ({len(files)} files checked).")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
