# ADR-0005: Disk stays untouched until commit or patch export

Status: Accepted 2026-12-09

## Context

In-place tools like `sed -i` mutate files immediately. Half-finished
multi-file refactors or parallel subagent experiments leave dirty
working trees that break builds and confuse Git. Running `git` commands
on every agent edit also hits `.git/index.lock` contention under high
concurrency.

## Decision

All `tx` edits stage in daemon RAM. The working tree on disk stays
untouched until an explicit boundary operation:

1. `tx commit [path...]`: writes dirty buffers using a hidden temp file
   in the same directory followed by an atomic rename.
2. `tx export --tar <file.tar.gz>`: writes a tarball of numbered,
   `git am`-compatible `.patch` files (one per staged transaction, with
   actor and intent headers) while leaving the working tree clean.
3. `tx export --patch`: prints a single unified diff to stdout.

`tx` hashes each file on load (`sha256`). If an external tool modifies
a dirty file on disk before commit, `tx` refuses to overwrite it and
returns exit code 4 (`STALE`).

Rejected alternatives:

- Immediate write on every edit: breaks atomicity and makes multi-agent
  experiments unsafe to roll back.
- Git commit per edit: `.git/index.lock` serializes concurrent agents
  and pollutes repository history.

## Consequences

- Working directory stays clean during speculative or parallel agent
  runs.
- Cloud or sandboxed agents can ship kilobyte `.tar.gz` patch bundles
  back to a human machine for review and `git am`.
- Atomic rename prevents half-written files on crash.
- External tools (compilers, test runners) do not see staged edits
  until `tx commit` runs.
