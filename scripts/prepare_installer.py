#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Require SHA-256 verification with native Linux and macOS tools."""

from pathlib import Path
import sys

# cargo-dist 0.34.0 skips verification when stock macOS lacks sha256sum.
ORIGINAL_SHA256 = """            if ! check_cmd sha256sum; then
                say "skipping sha256 checksum verification (it requires the 'sha256sum' command)"
                return 0
            fi
            _calculated_checksum="$(sha256sum -b "$_file" | awk '{printf $1}')"
"""

VERIFIED_SHA256 = """            if check_cmd sha256sum; then
                _calculated_checksum="$(sha256sum -b "$_file" | awk '{printf $1}')"
            elif check_cmd shasum; then
                _calculated_checksum="$(shasum -a 256 -b "$_file" | awk '{printf $1}')"
            else
                err "SHA-256 verification requires sha256sum or shasum"
            fi
"""


def prepare_installer(text: str) -> str:
    if text.count(ORIGINAL_SHA256) == 1 and VERIFIED_SHA256 not in text:
        return text.replace(ORIGINAL_SHA256, VERIFIED_SHA256)
    if text.count(VERIFIED_SHA256) == 1 and ORIGINAL_SHA256 not in text:
        return text
    raise ValueError("Unexpected cargo-dist SHA-256 verifier; review the pinned template")


def main() -> None:
    installer = Path(sys.argv[1])
    prepared = prepare_installer(installer.read_text(encoding="utf-8"))
    installer.write_text(prepared, encoding="utf-8")


if __name__ == "__main__":
    main()
