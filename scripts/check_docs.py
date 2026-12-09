#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Verify skill sync, documentation links, book navigation, and prose layout."""

from __future__ import annotations

import re
import sys
from pathlib import Path
from urllib.parse import unquote, urlsplit

ROOT = Path(__file__).resolve().parent.parent
CANONICAL_SKILL = ROOT / ".agents/skills/tx/SKILL.md"
MIRROR_SKILLS: tuple[Path, ...] = (ROOT / ".claude/skills/tx/SKILL.md",)
MD_LINK_RE = re.compile(r"\[([^\]]+)\]\(([^)]+)\)")
MD_REFERENCE_RE = re.compile(r"^\s{0,3}\[[^\]]+\]:\s+(\S+)")


def prose_lines(text: str) -> list[tuple[int, str]]:
    lines: list[tuple[int, str]] = []
    fence = ""
    for number, line in enumerate(text.splitlines(), 1):
        stripped = line.lstrip()
        marker = re.match(r"(`{3,}|~{3,})", stripped)
        if marker:
            token = marker.group(1)
            rest = stripped[len(token) :]
            if not fence:
                if token[0] != "`" or "`" not in rest:
                    fence = token
                    continue
            else:
                if (
                    token[0] == fence[0]
                    and len(token) >= len(fence)
                    and rest.strip() == ""
                ):
                    fence = ""
                continue
        if not fence:
            lines.append((number, line))
    return lines


def markdown_targets(text: str) -> list[str]:
    targets: list[str] = []
    for _, line in prose_lines(text):
        line = re.sub(r"`+[^`]*`+", "", line)
        for match in MD_LINK_RE.finditer(line):
            parts = match.group(2).strip().split()
            if not parts:
                continue
            targets.append(parts[0].strip("<>"))
        if match := MD_REFERENCE_RE.match(line):
            targets.append(match.group(1).strip("<>"))
    return targets


def check_source_links(doc: Path, root: Path) -> list[str]:
    errors: list[str] = []
    if not doc.is_file():
        return [f"missing doc file: {doc.relative_to(root)}"]
    root_resolved = root.resolve()
    for target in markdown_targets(doc.read_text(encoding="utf-8")):
        parsed = urlsplit(target)
        if parsed.scheme or parsed.netloc or not parsed.path:
            continue
        resolved = (doc.parent / unquote(parsed.path)).resolve()
        if (
            parsed.path.startswith("/")
            or not resolved.is_relative_to(root_resolved)
            or not resolved.exists()
        ):
            errors.append(f"broken link in '{doc.relative_to(root)}': '{target}'")
    return errors


def check_layout(doc: Path, root: Path) -> list[str]:
    errors: list[str] = []
    for number, line in prose_lines(doc.read_text(encoding="utf-8")):
        if MD_REFERENCE_RE.match(line):
            continue
        visible = re.sub(r"`+[^`]*`+", "CODE", line)
        if "\u2014" in visible:
            errors.append(f"{doc.relative_to(root)}:{number}: em dash in prose")
        if line.lstrip().startswith(("|", "#")):
            continue
        # Link destinations do not determine the width of rendered prose.
        visible = MD_LINK_RE.sub(r"\1", line)
        if len(visible) > 78:
            errors.append(f"{doc.relative_to(root)}:{number}: prose exceeds 78 columns")
    return errors


def check_summary(docs: Path) -> list[str]:
    summary = docs / "SUMMARY.md"
    if not summary.is_file():
        return ["missing docs/SUMMARY.md"]
    errors: list[str] = []
    listed: set[Path] = set()
    for target in markdown_targets(summary.read_text(encoding="utf-8")):
        parsed = urlsplit(target)
        if parsed.scheme or parsed.netloc:
            continue
        chapter = (docs / unquote(parsed.path)).resolve()
        if not chapter.is_file():
            errors.append(f"missing chapter in SUMMARY.md: {target}")
        if chapter in listed:
            errors.append(f"duplicate chapter in SUMMARY.md: {target}")
        listed.add(chapter)
    return errors


def check_skills(errors: list[str]) -> None:
    if not CANONICAL_SKILL.is_file():
        errors.append(f"missing canonical skill: {CANONICAL_SKILL.relative_to(ROOT)}")
        return
    canonical = CANONICAL_SKILL.read_bytes()
    for mirror in MIRROR_SKILLS:
        relative = mirror.relative_to(ROOT)
        if not mirror.exists():
            errors.append(f"missing mirror skill: {relative}")
            continue
        if mirror.read_bytes() != canonical:
            errors.append(
                f"skill drift: '{relative}' differs from '{CANONICAL_SKILL.relative_to(ROOT)}'"
            )


def main() -> int:
    errors: list[str] = []
    check_skills(errors)
    sources = [ROOT / "README.md", ROOT / "AGENTS.md", ROOT / "llms.txt"]
    sources.extend(sorted((ROOT / "docs").rglob("*.md")))
    sources.extend(sorted((ROOT / ".agents/skills/tx").rglob("*.md")))
    for doc in sources:
        errors.extend(check_source_links(doc, ROOT))
        if doc.is_file():
            errors.extend(check_layout(doc, ROOT))
    errors.extend(check_summary(ROOT / "docs"))
    for error in errors:
        print(f"ERROR: {error}", file=sys.stderr)
    if errors:
        return 1
    print("OK: skills, source links, book navigation, and prose layout")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
