# ADR-0013: tx run builds the staged edits of one agent in a view

Status: Accepted 2026-12-17; revised 2026-12-17

## Context

Agents stage edits in `.tx/state.db` (ADR-0005). Compilers and test
runners read files on disk, so they see staged edits only after
`tx commit`. An agent that commits to build its change also exposes
incomplete work to the other agents. A Git worktree for each agent needs
a checkout, a Git index, and its own build cache (ADR-0003).

## Decision

`tx run [--agent A] -- CMD` runs `CMD` in a view. A view is the
repository plus the staged edits of agent `A`. The staged edits of other
agents are not in the view. `tx run` never writes source files. Files
that `CMD` writes go to a build directory for each agent in
`.tx/views/`. This directory stays between runs, so builds stay
incremental.

On Linux, `bwrap` 0.11 or later runs `CMD` in new user, mount, and PID
namespaces. An overlay at the real repository path has these layers,
from bottom to top: the repository, the base text of files that are
dirty on disk, the staged edits of `A`, and the build directory of `A`.
Tools see the real path, so absolute paths in tool state stay correct.

On macOS, a `clonefile` copy of the repository at a fixed path for each
agent is the view. Before each run, `tx` copies only the files that
changed since the last run. `CMD` runs in its own process group. A
watchdog process stops the group when `tx` stops.

Cleanup never depends on code that runs at exit. The kernel owns the
temporary resources: namespaces, mounts, and `flock` locks. Each step on
disk is atomic or idempotent. The next `tx run` or `tx gc` repairs the
state after a crash.

If another agent has a staged edit that overlaps an edit of `A` in one
file, `tx run` refuses to start. The error names the other agent.

After `CMD` stops, `tx` stages each tracked file that `CMD` changed as
an edit by `A`. It does this also when `CMD` fails. It does not stage
untracked files or the target of a symlink. It skips each file that
`tx` cannot load as a buffer, such as a binary file, and lists it on
stderr.

`tx run` uses the exit codes of Unix wrapper commands such as `env`.
It exits with the code of `CMD`. If a signal stops `CMD`, `tx run`
stops itself with the same signal, or exits with 128 plus the signal
number. It exits with 127 if `CMD` is not found, and with 126 if
`CMD` cannot run. It exits with 125 if it fails before `CMD` starts
or if the write-back fails. `tx` writes its messages to stderr only.

Rejected alternatives:

- A FUSE filesystem: the kernel caches the pages of a file for all
  processes, so one agent can read the content of another. macOS needs
  the macFUSE kernel extension.
- A symlink farm: `realpath` and build tools resolve each link to the
  repository, so they read files without the staged edits.
- A Git worktree for each agent: see ADR-0003.

## Consequences

- Builds see the staged edits of one agent before `tx commit`. Source
  files stay unchanged until commit (ADR-0005).
- Each agent has its own build directory. The first build in a view is
  a full build.
- On macOS, tool state that stores the absolute repository path, such as
  `CMakeCache.txt` or a Python `.venv`, points at the repository.
  Delete that state in the view.
- On macOS, a process that leaves the process group can outlive
  `tx run`.
- One agent has one view. Two builds of different changes need two
  agent names.
- A command that itself exits with 125, 126, or 127 looks like a `tx`
  error. `env` has the same limit.
- Linux needs `bwrap` 0.11 or later. Windows is not supported.
