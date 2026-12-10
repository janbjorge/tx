# ADR-0005: Commit writes source files, and export writes patches

Status: Accepted 2026-12-09; revised 2026-12-10

## Context

Agents need to review or undo incomplete edits before builds use them.
In-place tools such as `sed -i` change files immediately. Incomplete
multi-file refactors can break builds or mix with other agents' changes.
A Git commit for each edit also causes `.git/index.lock` contention
under high concurrency.

## Decision

All `tx` edits stage in daemon RAM. These edits do not replace source
files until `tx commit`. Background persistence writes the daemon cache,
not the staged source files.

1. `tx commit [path...]` writes selected dirty buffers to disk.
   It first writes a hidden temporary file for each file in its directory.
   It then replaces each target through an atomic rename.
2. `tx export --tar <file.tar.gz>` writes a tarball inside the workspace.
   The tarball contains numbered, `git am`-compatible `.patch` files.
   Each staged transaction produces one patch with actor and intent
   headers. Export writes an artifact; it does not apply staged changes
   to their source files.
3. `tx export --patch` prints a single unified diff to stdout.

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
  An exported tarball can appear as an untracked or modified file.
- Cloud or sandboxed agents can return `.tar.gz` patch bundles for review
  and `git am`.
- Atomic rename avoids exposing a partially written target file.
  It does not provide an all-or-nothing multi-file commit.
- Compilers and test runners read staged changes only after `tx commit`
  writes the relevant files.
