# ADR-0014: tx run builds on staged edits in a memory view

Status: Accepted 2026-12-20; revised 2026-12-26

## Context

Builds and tests read the disk (ADR-0005). An agent that wants to build
its staged edits must commit them first. A commit also writes the files
of the agent to disk, where every other agent and the human see them.

A copy of the repository for each agent avoids this. It costs time and
space, and it hides the staged edits of the other agents behind branches
and merges (ADR-0003).

## Decision

`tx run -- <cmd>` runs a command on a view. The view is the repository on
disk plus the staged edits of one agent. The command writes only to
memory. When the command exits, the view is gone. Nothing returns to the
repository. The exit code, stdout and stderr are the result.

- D1. The view of agent A is the repository on disk plus the full content
  of every dirty buffer that holds a staged transaction of A. This is the
  filter of a bare `tx commit` without its check for foreign edits. A
  file that also holds edits of another agent shows its full buffer
  content. `tx run` does not refuse in that case. It names those agents on
  stderr. A file with a staged deletion is absent, and a renamed file keeps
  its mode. `tx run` refuses a file that changed on disk after its edit, as
  `tx commit` does. A test of old text says nothing about the disk.
- D2. Nothing comes back from the view. There is no write-back and no
  manifest.
- D3. `tx run` reads the staged edits once, in a read transaction, before
  the command starts. Edits staged later do not change a running view. The
  disk below the view is live, so a commit of another agent does.
- D4. `target/` and `.tx/` at the root are not in the view. `tx run` sets
  `CARGO_TARGET_DIR=<root>/.tx/cache/<agent>/target` unless the caller set
  it to a value that is not empty. This cache is on disk and survives
  runs, so incremental builds stay fast. On Linux, `tx run` refuses a
  cache dir that holds the repository or the start dir. A writable bind
  of that dir would put the writes of the command on disk.
  `tx run` refuses a symlink on the paths that it writes under `.tx/`, because
  a repository can commit one.
- D5. Each agent has one run at a time. A second run of the same agent
  fails at once with a clear message. The lock file is
  `<root>/.tx/run/<agent>.lock`.
- D6. Linux needs bubblewrap 0.11 or later. `tx run` checks
  `bwrap --version` and refuses older versions. There is no fallback.
- D7. The macOS mount line is exactly this, with P the server port:

  ```
  mount_nfs -o locallocks,vers=3,tcp,soft,nobrowse,deadtimeout=2,\
    actimeo=1,rsize=131072,port=P,mountport=P localhost:/ <dir>
  ```

  `locallocks` is required, because rustc incremental builds use flock.
  `actimeo=120` serves stale data. `actimeo=1` costs nothing measurable.
- D8. The macOS view is mounted at `<root>/.tx/run/<agent>/view`. This
  path is stable, so incremental builds survive. The Linux view is an
  overlay mounted at the repository path inside the sandbox.
- D9. The command runs in its own process group. SIGINT and SIGTERM to
  `tx` go to that group. `tx run` exits with the code of the command,
  or 128 plus the signal number. If `tx` dies, a watcher process kills the
  group, because macOS does not end a process with its parent.
- D10. The spike code in `~/src/tx-spikes/overlay` is a reference only.
  The module is written again in this repository.
- D11. The macOS view has another path than the repository, so an absolute
  path goes around it. `tx` starts the command under `sandbox-exec`. The
  repository on disk is then read-only, except the view and the build cache.
  A staged file cannot be read there. A wrong path fails, and does not test
  old text. `sandbox-exec` does not nest, so a command that uses it fails.
- D12. On Linux, the home of the user gets a memory overlay of its own.
  Without it, each tool with a cache in the home fails, because all paths
  outside the repository are read-only. Only the crate downloads and the
  package lock of cargo stay on disk.

### Backends

On Linux, `tx` starts bubblewrap with a tmpfs overlay over the
repository. The staged files form a second lower layer. The kernel frees
the overlay when the sandbox exits, also after SIGKILL of `tx`. Both
`--unshare-pid` and `--die-with-parent` are required. A staged deletion is
an `rm` inside the view, before the command. A whiteout in the second layer
fails in a container, where the temp dir is often an overlay: the kernel
refuses to make a whiteout there.

On macOS, `tx` runs an NFSv3 server on loopback. A copy-on-write overlay
in the `tx` heap backs it, with the repository as the read-only lower
layer. `tx` mounts it as a normal user. If `tx` dies, macOS drops the
mount by itself in 8 to 30 s, and readers get EIO.

### Layers (ADR-0006)

- `tx-domain` holds `ViewSpec`: the staged files and the hidden names,
  checked for plain relative paths.
- `tx-app` holds `Workspace::view_files`, the `Sandbox` port, and the
  `run` use case. The use case reads the snapshot, ends the store
  transaction, then calls the port.
- A new crate `tx-sandbox` implements the port. It alone depends on
  `tokio`, `libc` and an NFS server, and it spawns processes.
- `tx-cli` adds the `run` command.

## Rejected alternatives

- A git worktree for each agent needs a full checkout and a cold
  `target/`. The staged edits of the other agents stay out of it.
- A `clonefile` clone of the repository for each agent took 8 s and
  180 MB, and 0.2 to 1 GB for each slot after a build. A `rm -rf` of a
  clone took about 50 s. Clones also stay behind after a crash.
- A write-back of the command output into the staged buffers needs rules
  for conflicts, for generated files, and for the other agents. It breaks
  ADR-0005, where disk changes only at commit. The agent can read the
  output of the command and stage what it wants.

## Consequences

- `tx run` leaves the repository on disk unchanged, and no process or
  mount stays after the run. After a crash, macOS needs 8 to 30 s to drop
  its mount.
- The overlay on this repository built cold in 14.96 s, against 16.01 s
  native. A new server at the same path recompiled 0 crates.
- `ubuntu-latest` ships bubblewrap 0.9, so the Linux e2e tests run in a
  container that `testcontainers` starts. They run on each host with Docker.
  A container cannot run the macOS backend, so its e2e tests need a Mac.
- Outputs of the command are not kept. `target/` is outside the view.
