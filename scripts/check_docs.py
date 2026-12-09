#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Verify agent skill sync and relative doc links."""

from __future__ import annotations

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CANONICAL_SKILL = ROOT / ".agents/skills/tx/SKILL.md"
MIRROR_SKILLS: tuple[Path, ...] = (ROOT / ".claude/skills/tx/SKILL.md",)
LINK_CHECK_FILES: tuple[Path, ...] = (
    ROOT / "README.md",
    ROOT / "llms.txt",
    CANONICAL_SKILL,
)
MD_LINK_RE = re.compile(r"\[[^\]]+\]\(([^)]+)\)")


def check_skills(errors: list[str]) -> None:
    if not CANONICAL_SKILL.is_file():
        errors.append(f"missing canonical skill: {CANONICAL_SKILL.relative_to(ROOT)}")
        return

    canonical = CANONICAL_SKILL.read_bytes()
    for mirror in MIRROR_SKILLS:
        rel = mirror.relative_to(ROOT)
        if not mirror.exists():
            errors.append(f"missing mirror skill: {rel}")
            continue
        if mirror.read_bytes() != canonical:
            errors.append(
                f"skill drift: '{rel}' differs from '{CANONICAL_SKILL.relative_to(ROOT)}'"
            )


def check_links(errors: list[str]) -> None:
    for doc in LINK_CHECK_FILES:
        rel_doc = doc.relative_to(ROOT)
        if not doc.is_file():
            errors.append(f"missing doc file: {rel_doc}")
            continue

        text = doc.read_text(encoding="utf-8")
        for match in MD_LINK_RE.finditer(text):
            target = match.group(1).strip()
            if target.startswith(("http://", "https://", "mailto:", "#")):
                continue
            path_part = target.split("#", 1)[0]
            resolved = (doc.parent / path_part).resolve()
            if not resolved.exists():
                errors.append(f"broken link in '{rel_doc}': '{target}'")


def main() -> int:
    errors: list[str] = []
    check_skills(errors)
    check_links(errors)

    if errors:
        for err in errors:
            print(f"ERROR: {err}", file=sys.stderr)
        return 1

    print("OK: agent skills are synced and doc links resolve")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
