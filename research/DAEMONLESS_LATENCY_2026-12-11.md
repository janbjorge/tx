# Latency before and after the daemon removal

Status: 2026-12-11. Baseline for task 1 of `plans/drop-daemon.md`, and
the rerun after task 3.
This note records measurements and makes no decision.

The numbers are **[R]**: `bench/latency.py` printed them on one run.
Explanations of the numbers are **[I]** unless a line says otherwise.

## Setup

- Binary: `target/debug/tx` (`tx 0.3.0`, dev profile), built from
  commit `551c007` plus the uncommitted work in the tree. **[R]**
- Machine: Apple M2 Pro, arm64, macOS. Other agents and daemons ran on
  the same machine during the run. **[R]**
- Workspace: a temp copy of the `before/` tree of
  `bench/corpus/tasks/gleam/02e8e613d6`. It is the largest task. It
  holds one file, `language-server/src/code_action.rs`, 481,699 bytes.
  **[R]**
- Each command runs as a new process with `--root`. One warm-up
  `status` call spawns the daemon before the timed calls. **[R]**
- 50 calls for each command. p50 and p95 are nearest-rank values. **[R]**

What each row times:

- `peek`: `tx peek <file> 100..140`.
- `status`, `log`: the default output.
- `exec`: a program that inserts one comment line after the last line
  of the main file. The staged state grows by one transaction per call.
- `commit`: `tx commit <file>`. An untimed `exec` stages one edit
  before each timed commit.
- `peek x8`: 10 rounds of 8 threads that start `tx peek` at one
  barrier, each on a different span. "per call" is the time of each
  process (80 samples). "wall" is the time of each round (10 samples).
- `--version`: process start and exit with no daemon call. It is the
  floor for every other row.

## Results

Process start floor: `--version` p50 10.4 ms, p95 13.4 ms. **[R]**

The first call in a fresh workspace took 35.2 ms. It includes the
daemon spawn. **[R]**

| Command | Small p50 ms | Small p95 ms | Large p50 ms | Large p95 ms |
| --- | ---: | ---: | ---: | ---: |
| peek | 11.8 | 16.8 | 11.1 | 14.2 |
| status | 11.5 | 15.5 | 11.2 | 15.0 |
| log | 11.1 | 14.7 | 11.7 | 15.2 |
| exec | 22.8 | 24.4 | 22.2 | 23.7 |
| commit | 129.8 | 132.8 | 128.6 | 136.4 |
| peek x8, per call | 26.2 | 46.9 | 28.1 | 53.9 |
| peek x8, wall | 44.6 | 53.9 | 44.1 | 61.6 |

Store size, the SQLite file plus its WAL and SHM files: **[R]**

| Point | Bytes |
| --- | ---: |
| After the small run | 6,640,992 |
| Large state, before the timed calls | 14,256,168 |
| After the large run | 14,293,032 |

## How the large state was built

`build_large_state` in `bench/latency.py` runs after the small run.
**[R]**

1. It writes 49 extra files, `extra/file_00.rs` to
   `extra/file_48.rs`. Each file is the first 1000 lines of the main
   file. With the main file, the workspace has 50 files.
2. It runs 950 `exec` calls. Each call inserts one line in one file,
   round robin over the 50 files. Then one bare `tx commit` writes them
   all. These 950 transactions become finished log rows.
3. It runs one more `exec` on each of the 50 files. This leaves 50
   dirty buffers and 50 staged transactions.

The script reads `tx status --json` and `tx log --json` to check the
result. It printed "50 dirty buffers, 1050 log rows". The build took
14.0 s. **[R]**

The log has 1050 rows, not 1000. The small run left 100 finished rows.
`FINISHED_TX_LIMIT` (`crates/tx-app/src/workspace.rs:47`) keeps the
newest 1000 finished rows. The 50 staged rows are extra. **[R]**

During the timed large run, each `commit` writes only the main file.
The other 49 buffers stay dirty. The script printed "49 dirty buffers,
1049 log rows" at the end. **[R]**

## Observations

- With the daemon, `peek`, `status` and `log` cost 0.7 ms to 1.4 ms
  more than process start at p50. **[R]** The daemon holds the state in
  memory, so the store size does not reach these calls. **[I]**
- Between the two states, the p50 of each row moves by 1.9 ms or less.
  The largest move is `peek x8` per call. **[R]**
  A daemonless build that loads the whole store on every call can
  change this. The plan estimates a full snapshot load of 9.5 ms to
  26.6 ms in Python. **[R]** (`plans/drop-daemon.md`, A4)
- `commit` is the slowest command, near 130 ms in both states. **[R]**
  `crates/tx-app/src/store.rs:201` and `:227` call `sync_all` on the
  temp file and on its directory. **[R]** On macOS, Rust `sync_all`
  uses `F_FULLFSYNC`, which can take tens of ms per call. **[U]**
  The fsync calls are a likely cause of most of the 130 ms. **[I]**
- 8 parallel peeks take about 26 ms to 28 ms per call at p50, against
  about 11 ms for one peek. **[R]** Process start contention on the
  machine and the daemon's lock can both add to this. The data does
  not separate the two. **[I]**
- The plan's estimate of process start is 12.2 ms. This run measured
  10.4 ms at p50 for the debug binary. **[R]**

## After the daemon removal (task 3)

Two reruns of `bench/latency.py`, unchanged, against `target/debug/tx`
on the same machine. **[R]**

- Run A: commit `64a6f51`. Each request loads every stored buffer.
- Run B: commit `9bdeed3`. `peek`, `exec` and the per-file requests
  load only the buffers that they name. `log` loads no buffer.
  `status` and `commit` still load every buffer.

Process start floor: run A p50 10.3 ms, run B p50 12.2 ms. **[R]**
The first call in a fresh workspace took 27.7 ms (A) and 27.5 ms (B).
No daemon starts. **[R]**

Small state, p50 / p95 in ms: **[R]**

| Command | Baseline | Run A | Run B |
| --- | ---: | ---: | ---: |
| peek | 11.8 / 16.8 | 54.5 / 60.3 | 57.2 / 59.5 |
| status | 11.5 / 15.5 | 12.8 / 17.2 | 13.2 / 17.7 |
| log | 11.1 / 14.7 | 12.4 / 13.8 | 12.4 / 15.3 |
| exec | 22.8 / 24.4 | 103.1 / 107.6 | 103.8 / 107.6 |
| commit | 129.8 / 132.8 | 156.5 / 162.7 | 156.8 / 161.3 |
| peek x8, per call | 26.2 / 46.9 | 262.2 / 579.8 | 260.3 / 568.5 |
| peek x8, wall | 44.6 / 53.9 | 571.3 / 587.5 | 569.1 / 599.9 |

Large state, p50 / p95 in ms: **[R]**

| Command | Baseline | Run A | Run B |
| --- | ---: | ---: | ---: |
| peek | 11.1 / 14.2 | 130.4 / 135.2 | 67.9 / 72.8 |
| status | 11.2 / 15.0 | 101.6 / 106.2 | 102.9 / 106.5 |
| log | 11.7 / 15.2 | 107.7 / 109.8 | 19.9 / 24.4 |
| exec | 22.2 / 23.7 | 170.7 / 176.0 | 109.4 / 113.4 |
| commit | 128.6 / 136.4 | 224.0 / 240.5 | 222.1 / 226.0 |
| peek x8, per call | 28.1 / 53.9 | 626.8 / 1180.8 | 286.2 / 597.0 |
| peek x8, wall | 44.1 / 61.6 | 1094.2 / 1200.3 | 597.5 / 619.9 |

Other numbers from the runs: **[R]**

| Point | Run A | Run B |
| --- | ---: | ---: |
| Large state build | 105.9 s | 26.8 s |
| Store bytes after the small run | 2,240,512 | 2,240,512 |
| Store bytes, large state | 6,557,696 | 6,557,696 |
| Store bytes after the large run | 6,594,560 | 6,594,560 |

The script printed "50 dirty buffers, 1050 log rows" before and "49
dirty buffers, 1049 log rows" after the large run, as in the baseline.
**[R]**

### Observations after the removal

- Every command is slower than the baseline at p50 in both runs. **[R]**
- `status` and `log` in the small state stay within 1.7 ms of the
  baseline. That store holds no buffer when they run. **[R]**
- In the large state, run B cuts `peek` by 62.5 ms, `log` by
  87.8 ms and `exec` by 61.3 ms at p50 against run A. `status` and
  `commit` do not change, and they still load all 50 buffers. **[R]**
- `peek` in the small state costs 41.7 ms (A) and 44.0 ms (B) more
  than `status` at p50, with no stored buffer. **[R]** Each call now reads the 481,699-byte
  file, splits it into lines and hashes it. The daemon kept that buffer
  in memory. **[I]** The dev profile builds `sha2` and `serde_json`
  without optimization, which can make this part slower than in a
  release build. **[U]** No release build was measured.
- `peek x8` wall time is close to 8 single peeks in sequence. **[R]**
  A peek records a focus event, so it takes the SQLite write lock for
  its whole run. The 8 peeks then run one after the other. **[I]**
- The large-state build is faster in run B because each seeding
  `exec` loads one buffer instead of 50. **[I]**
- The store is 2 to 3 times smaller than in the baseline. **[R]**
  The cause is not measured. **[U]**

## Limits

- One run on one machine with other load. Single numbers can move by a
  few ms between runs. A 3-call trial run gave the same order of
  numbers. **[R]**
- Debug build only. No release profile was built. **[R]**
- The 49 extra files are copies of one Rust file, not real projects.
  The store is 14.3 MB, larger than the 5.8 MB of the real database in
  the plan estimate. **[R]**

## Rerun

```bash
cargo build -p tx-cli
uv run --script bench/latency.py
uv run --script bench/latency.py --tx target/debug/tx --calls 50
```

The script runs `tx init` when the binary lists an `init` command. It
runs `tx shutdown` when the binary lists `shutdown`. It reads the
store size from `.tx/state.db` or from `~/.cache/tx/<hash>.db`. It
deletes the temp workspace and its cache files at the end. **[R]**
