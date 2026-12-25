# ADR-0012: Workspace state lives in .tx/ behind the Store port

Status: Accepted 2026-12-11; revised 2026-12-25

## Context

Until 2026-12-11, a local daemon held the staged buffers in RAM. It kept
a socket and a SQLite database in `~/.cache/tx`, named by a hash of the
root path. The CLI had to spawn the daemon, connect, and check its
version. A daemon could outlive an upgrade of the binary. An abrupt
crash could lose writes that it had not yet flushed. The daemon already
saved each request to SQLite, so a command can do the same work itself.

The root was the current directory unless `--root` named another. A
command in a subfolder therefore used a different workspace.

## Decision

`tx` has no daemon. Each command opens `<root>/.tx/state.db`, runs its
request through `tx_app::handle` in one transaction, and exits.

The root is the nearest folder at or above the current directory that
has a `.tx/` folder, as Git finds `.git`. `--root` or `TX_ROOT`
overrides the search and must name a folder with `.tx/`. The search
starts from the canonical path, so a symlink or a wrong-case path gives
the same root. Outside a workspace, a command fails with exit code 2.

`tx init` creates `.tx/`, a `.gitignore` that ignores the folder, and
`state.db`. It gives `.tx/` mode `0700`, because `state.db` holds the text
of every file that `tx` read. It refuses a folder that already has `.tx/`.
`tx` never creates `.tx/` by itself.

`tx init` also writes the inode of `.tx/` to `.tx/origin`. Each command
refuses a `.tx/` whose inode differs. A repository can commit a `.tx/`, and
a later `tx commit` would write the edits that its author staged.

The state stays in one SQLite file in WAL mode. A request that can write
starts with `BEGIN IMMEDIATE` and waits up to 30 s for the lock. A
request that never writes starts with a deferred `BEGIN`. It reads one
consistent state and does not wait for a writer. `handle` picks the
kind from the request type. `find` also starts with a deferred `BEGIN`,
so its walk of the tree does not hold the lock. A short write transaction
then saves its reads. `find` repeats with `BEGIN IMMEDIATE` only when it
has a buffer to save. A read-only request that tries to write fails,
because a deferred transaction can lose its snapshot at the first write.
SQLite gives transactions across processes with no server.
Opening the store takes the lock only to create the schema. A current
schema needs no lock, so opens do not wait.

`schema.sql` holds the whole schema at one version. A new database gets
it in one step. The store refuses a database of any other version, and
`tx` has no migrations. While `tx` is at 0.x, a schema change needs a new
`tx init`.

The database must not become a copy of the source tree. It drops idle
clean buffers after 30 days and keeps the newest 1000 events. It keeps
the newest 1000 finished transactions, with at most 50 MiB of text. The
adapter owns the byte limits, because they concern storage and not edits.
A commit runs `VACUUM` when the file is over 100 MiB and more than half
free. `VACUUM` does not wait for a lock, and its failure does not fail the
commit. No limit drops staged work.

`tx-app` defines the `Store` port in `tx` terms, with no SQL types:
begin a write, begin a read, commit, rollback, load the state or the
buffers of some paths, apply a `PersistDelta`, append events, and read the
number of the newest event.
`tx-store-sqlite` implements it.
`tx-local` resolves the root, runs `tx init`, and opens the store.

`crates/tx-store-sqlite/tests/conformance.rs` holds the behaviour that
every adapter must keep. Each check is generic over `Store`. Another
adapter can replace SQLite when it passes these checks.

Rejected alternatives:

- The daemon: see the context.
- State in `~/.cache/tx`: the user cannot see it beside the workspace.
  The file name hashes the root path, so a moved folder loses its state.
- Automatic init at the Git root: a parent folder can itself be a Git
  repository, so the guess can pick the wrong root.

## Consequences

- No process outlives a command, except a running `tx watch`. An
  upgrade takes effect at the next command.
- A request that replies has saved its change. A crash loses only the
  request that was running.
- `tx commit` writes source files before the store commits. After a
  crash between the two, the disk hash of each written buffer no longer
  matches. The next request that loads one fails with `STALE`. Then
  `tx reload` drops the buffer.
- Writers wait for each other. A long request delays the other writers.
  Read-only requests, such as `status` and `log`, do not wait.
- Each command pays process start and a store load. A request that names
  its paths loads only those buffers.
  `research/DAEMONLESS_LATENCY_2026-12-11.md` records the numbers.
- A nested `.tx/` starts a separate workspace. Commands refuse paths
  inside `.tx/`.
- A store with another schema version is refused. Commit the staged work
  with the `tx` that made it, delete `.tx/`, and run `tx init`.
