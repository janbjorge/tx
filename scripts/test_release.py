#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Test the release installer and installed binary without public uploads."""

from __future__ import annotations

import functools
import hashlib
import http.server
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import threading


def run(
    command: list[str], directory: Path, environment: dict[str, str], success: bool = True
) -> str:
    result = subprocess.run(
        command, cwd=directory, env=environment, capture_output=True, text=True, timeout=30
    )
    output = result.stdout + result.stderr
    assert (result.returncode == 0) == success, output
    return output


def environment_for(home: Path) -> dict[str, str]:
    environment = dict(os.environ)
    for key in list(environment):
        if key.startswith(("TX_", "INSTALLER_", "CARGO_DIST_", "XDG_")):
            del environment[key]
    environment.pop("GITHUB_PATH", None)
    environment.update(
        HOME=str(home),
        XDG_CONFIG_HOME=str(home / ".config"),
        ZDOTDIR=str(home),
        no_proxy="127.0.0.1,localhost",
    )
    return environment


def check_archive(archive: Path, installer: Path) -> None:
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    checksum = archive.with_suffix(archive.suffix + ".sha256").read_text().split()[0]
    assert digest == checksum, "Archive does not match its published checksum"
    assert digest in installer.read_text(), "Installer lacks this archive's checksum"
    with tarfile.open(archive) as package:
        paths = {str(Path(member.name).relative_to(archive.name.removesuffix(".tar.gz")))
                 for member in package.getmembers()}
    for required in ("tx", "SKILL.md", "references/hooks.md", "nvim/plugin/tx.lua", "LICENSE"):
        assert required in paths, f"Archive lacks {required}"


def check_workflow(binary: Path, directory: Path, environment: dict[str, str]) -> None:
    workspace = directory / "workspace"
    workspace.mkdir()
    greeting = workspace / "greeting.txt"
    greeting.write_text("Hello, world.\nKeep this line.\n")

    def command(*arguments: str, success: bool = True) -> str:
        return run([str(binary), *arguments], workspace, environment, success)

    try:
        assert "greeting.txt@v1" in command("find", "Hello", "greeting.txt")
        command("sub", "Hello, world.", "Hello from tx.", "greeting.txt", "--expect", "1")
        assert greeting.read_text() == "Hello, world.\nKeep this line.\n"
        assert "+Hello from tx." in command("diff", "greeting.txt")
        command("sub", "missing", "replacement", "greeting.txt", "--expect", "1", success=False)
        assert "+Hello from tx." in command("diff", "greeting.txt")
        command("undo")
        assert command("diff", "greeting.txt").strip() == ""
        command("sub", "Hello, world.", "Hello from tx.", "greeting.txt", "--expect", "1")
        command("commit", "greeting.txt")
        assert greeting.read_text() == "Hello from tx.\nKeep this line.\n"
    finally:
        command("shutdown")


def check_install(
    directory: Path, artifacts: Path, target: str, base_url: str, environment: dict[str, str]
) -> None:
    installer = artifacts / "tx-cli-installer.sh"
    command = ["sh", str(installer)]
    environment["TX_CLI_DOWNLOAD_URL"] = base_url
    binary = Path(environment["HOME"]) / ".local/bin/tx"
    manifest = json.loads((artifacts / "dist-manifest.json").read_text())
    version = manifest["releases"][0]["app_version"]

    run(command, directory, environment)
    assert run([str(binary), "--version"], directory, environment).strip() == f"tx {version}"
    assert "watch" in run([str(binary), "--help"], directory, environment)
    resolved = run(["sh", "-c", '. "$HOME/.profile"; command -v tx'], directory, environment)
    assert resolved.strip() == str(binary), "Shell setup does not expose the installed binary"
    check_workflow(binary, directory, environment)

    run(command, directory, environment)
    original = binary.read_bytes()
    for suffix in ("missing", "corrupt"):
        environment["TX_CLI_DOWNLOAD_URL"] = f"{base_url}/{suffix}"
        run(command, directory, environment, success=False)
        assert binary.read_bytes() == original, "Failed update changed the installed binary"

    environment["TX_CLI_DOWNLOAD_URL"] = base_url
    environment["TX_CLI_INSTALL_DIR"] = str(directory / "custom bin")
    environment["TX_CLI_NO_MODIFY_PATH"] = "1"
    run(command, directory, environment)
    custom = Path(environment["TX_CLI_INSTALL_DIR"]) / "tx"
    assert custom.read_bytes() == original
    print(f"OK: {target}: install, PATH, edit, undo, commit, reinstall, failed updates, custom path")


def main() -> None:
    target, location = sys.argv[1:]
    artifacts = Path(location).resolve()
    archive = artifacts / f"tx-cli-{target}.tar.gz"
    check_archive(archive, artifacts / "tx-cli-installer.sh")
    # Short paths keep macOS Unix sockets below the platform path limit.
    with tempfile.TemporaryDirectory(prefix="tx-release-", dir="/tmp") as temporary:
        directory = Path(temporary)
        home = directory / "home"
        home.mkdir()
        downloads = directory / "downloads"
        downloads.mkdir()
        shutil.copy2(archive, downloads / archive.name)
        corrupt = downloads / "corrupt"
        corrupt.mkdir()
        (corrupt / archive.name).write_bytes(b"not a release archive")
        handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=str(downloads))
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            base_url = f"http://127.0.0.1:{server.server_port}"
            check_install(directory, artifacts, target, base_url, environment_for(home))
        finally:
            server.shutdown()
            server.server_close()
            thread.join()


if __name__ == "__main__":
    main()
