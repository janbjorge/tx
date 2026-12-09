#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Check local links and fragments in the generated documentation site."""

from __future__ import annotations

import sys
import tomllib
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import unquote, urlsplit


class PageLinks(HTMLParser):
    def __init__(self) -> None:
        super().__init__()
        self.identifiers: set[str] = set()
        self.targets: list[str] = []

    def handle_starttag(
        self, tag: str, attributes: list[tuple[str, str | None]]
    ) -> None:
        for name, value in attributes:
            if value is None:
                continue
            if name == "id" or (tag == "a" and name == "name"):
                self.identifiers.add(value)
            if name in ("href", "src"):
                self.targets.append(value)


def local_target(
    source: Path, target: str, root: Path, site_url: str
) -> tuple[Path, str] | None:
    parsed = urlsplit(target)
    if parsed.scheme or parsed.netloc:
        return None
    path = unquote(parsed.path)
    if path.startswith("/"):
        if not path.startswith(site_url):
            raise ValueError(f"path is outside site base '{site_url}'")
        resolved = root / path.removeprefix(site_url)
    elif path:
        resolved = source.parent / path
    else:
        resolved = source
    resolved = resolved.resolve()
    if not resolved.is_relative_to(root):
        raise ValueError("path leaves the generated site")
    if resolved.is_dir():
        resolved /= "index.html"
    return resolved, unquote(parsed.fragment)


def check_book(root: Path, site_url: str) -> list[str]:
    root = root.resolve()
    errors: list[str] = []
    pages: dict[Path, PageLinks] = {}
    for path in sorted(root.rglob("*.html")):
        page = PageLinks()
        page.feed(path.read_text(encoding="utf-8"))
        pages[path] = page
    if root / "index.html" not in pages:
        return ["missing built index.html; run mdbook build first"]
    for source, page in pages.items():
        for target in page.targets:
            label = f"{source.relative_to(root)}: {target}"
            try:
                local = local_target(source, target, root, site_url)
            except ValueError as error:
                errors.append(f"{label}: {error}")
                continue
            if local is None:
                continue
            destination, fragment = local
            if not destination.is_file():
                errors.append(f"{label}: missing target")
            elif fragment and destination in pages:
                if fragment not in pages[destination].identifiers:
                    errors.append(f"{label}: missing fragment")
    return errors


def main() -> int:
    root = Path(__file__).resolve().parent.parent
    config = tomllib.loads((root / "book.toml").read_text(encoding="utf-8"))
    errors = check_book(
        root / config["build"]["build-dir"],
        config["output"]["html"]["site-url"],
    )
    for error in errors:
        print(f"ERROR: {error}", file=sys.stderr)
    if errors:
        return 1
    print("OK: built documentation links and fragments resolve")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
