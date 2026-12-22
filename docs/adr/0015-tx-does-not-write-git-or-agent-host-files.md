# ADR-0015: tx does not write Git or agent host files

Status: Accepted 2026-12-22

## Context

`tx commit` wrote each path below the root that is not in `.tx/`. Git runs
commands that `.git/config` names. An agent host reads its permissions from
`.claude/`. A prompt-injected agent could change both through `tx`, and the
host does not guard those writes as it guards its own edit tool.

## Decision

`tx exec` and `tx commit` refuse a path with a `.git` or `.claude` part, at
any depth and in any case. `tx peek` and `tx find` can still read such a
file. `tx hook` does not block the edit tool of the host for it.

Rejected alternative: a flag that allows the write. An agent can add a
flag to its command.

## Consequences

- An agent edits these files with its host, behind the prompts of the host.
- The list does not cover other tools that run a config file, such as
  `.vscode/`.
