# ADR-0005: Commit writes source files

Status: Accepted 2026-12-09; revised 2026-12-23

## Context

Agents need to review or undo incomplete edits before builds use them.
In-place tools such as `sed -i` change files immediately. Incomplete
multi-file refactors can break builds or mix with other agents' changes.
A Git commit for each edit also causes `.git/index.lock` contention
under high concurrency.

## Decision

All `tx` edits stage in the state database of the workspace, in
`.tx/state.db` (ADR-0012). These edits do not replace source files
until `tx commit`. Saving state writes that database, not the staged
source files.

`tx commit [path...]` writes selected dirty buffers to disk.
It first writes a hidden temporary file for each file in its directory.
It then replaces each target through an atomic rename. Last, it removes the
files that a staged edit deletes or renames, so a failure can leave a file
too many and loses no text.
`tx diff` prints the staged changes as a unified patch.

Commit is atomic per file, not across all selected files. If a later
rename fails, earlier completed renames remain on disk.

`tx` hashes each file on load (`sha256`). Before commit, it checks the
selected files for external changes. If a dirty file changed on disk,
`tx` refuses the commit with exit code 4 (`STALE`).

A later request compares a stat marker of the file first: size, inode,
and modification and change times. `tx` reads and hashes the file again
only when the marker changed. The commit check always hashes.

Rejected alternatives:

- An immediate write for each edit exposes incomplete changes.
  It also makes parallel experiments difficult to undo safely.
- A Git commit for each edit serializes agents through `.git/index.lock`.
  It also adds incomplete work to repository history.

## Consequences

- Staging alone does not change source files in the working directory.
- Atomic rename avoids exposing a partially written target file.
  It does not provide an all-or-nothing multi-file commit.
- Compilers and test runners in the working directory read staged
  changes only after `tx commit` writes the relevant files.
