# SQLite findings ranked by gain

Date: 2026-12-11. Sources: `2026-12-11-study.md` and
`2026-12-11-layouts.md` in this folder. Tags: `R` = run here, `I` =
inference. The ranking uses the current use of `tx`: several agents
in parallel on one workspace, and a small state database (0.58 MB, 17
buffers). This file ranks options. It makes no decisions.

Win metric: milliseconds saved per 1000 `tx` requests, as a share of
the time those requests take. 1000 requests take about 10,000 ms, most
of it process start (R: `tx --version` 8.92 ms, `tx status` 10.30 ms).

Request mix per 1000 (assumption): 600 peek, 150 find, 110 exec, 70
commit, 40 status or diff, 10 log, 20 undo or reload. The real
`.tx/state.db` events support the peek, exec, and commit shares (R:
80 peek, 11 applied, 9 committed). Find and status leave no events, so
their shares are a guess. 280 of the 1000 requests load every buffer
(I, from `touched_paths` in `crates/tx-app/src/service.rs:111`).

Computed with `python3` from the measured numbers (script was
`/tmp/txwal/mix/win.py`).

| Rank | Option | Win, real DB (ms per 1000) | Win, large state (ms per 1000) | Cost | State |
|---|---|---|---|---|---|
| 1 | Read-only requests use `BEGIN` | 684, about 7% (I, with 4 agents; scaled from a test with 50% read-only requests, mean 22.60 to 15.75 ms). Tails: status 886-943 to 15-41 ms behind a long writer (R) | Same | About 10 lines | Open |
| 2 | Watch keeps one connection, checks `data_version` | Per watch hour: 17.9 s to 0.072 s of open cost, and 36,000 fewer write-lock grabs (R open time, I count) | Same | Done | Not committed |
| 3 | Open skips the migration lock | One less write-lock grab per request. Solo latency unchanged (R: 11.4 ms both). Contention gain not measured | Same | Done | Not committed |
| 4 | Trim events in batches | 2,472,000 WAL bytes per 1000 (I, 600 peeks at the cap). Time gain not measured | Same | Small | Open |
| 5 | `PutClientState` skips the snapshot | About 0.24 ms per watch save (I) | 1.6 ms per save (R) | Small | Open |
| 6 | Busy handler with short sleeps | Not measured. Tails up to 2231 ms with 8 workers (R) | Same | Small | After rank 1 |
| 7 | Load `base_lines_json` only when needed | 32.6, 0.3% | 17,273, a large share (synthetic 57 MB DB) | Medium | Premature |
| 8 | Lines as offset `BLOB` | 26.3, 0.3% | 6,793 | Migration | Premature |
| 9 | Index `reads(rel_path)` | About 0 (7 rows) | 132.2 at 20,007 rows | Migration | Premature |

Ranks 7 to 9 matter only with large staged state. Rank 7 then saves more
than rank 8.


## No gain or harmful

- PRAGMA changes (`cache_size`, `page_size`, `synchronous`,
  `wal_autocheckpoint`, `journal_size_limit`, `optimize`): within
  noise (R).
- `mmap_size`: 4.9% on a 57 MB DB, none on the real DB (R). An I/O
  error on a mapped page stops the process (U,
  https://www.sqlite.org/mmap.html).
- `SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE`: the WAL grew to 27.8 MB in 1500
  requests (R). Harmful.
- One row per line: load 1.14x slower than JSON and 1.74x the size (R).
- Notify-based watch: misses changes on network filesystems and some
  mounts (U, https://docs.rs/notify/latest/notify/).

## Check

- Watch must not hold a read transaction between polls. An open read
  transaction let the WAL grow to 15 MB in 3000 writes (R). The code
  reads each query to its end (I). A test is not written.
