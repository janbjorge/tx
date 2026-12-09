# Command reference

Use this page to choose a command.
Run `tx <command> --help` for the exact flags in your installed version.

## Global options

| Option | Environment | Purpose |
| --- | --- | --- |
| `--root <path>` | `TX_ROOT` | Set the workspace root. |
| `--agent <name>` | `TX_AGENT` | Set the transaction actor. |

The root defaults to the current directory.
The actor defaults to `agent`.
Paths in requests are relative to the workspace root.

## Find and read

```text
tx find <regex> [path...] [--max N]
tx peek <path> [N | start..end]
tx peek <path> --block <kind>:<line>
```

`find` returns at most 50 matches by default.
It trims and clips match text. Do not copy that output as file content.
Use `peek` when you need the exact lines.

Ranges use one-based line numbers and include both endpoints.
Block kinds are `indent`, `brace`, `bracket`, `paren`, and `para`.

## Edit

```text
tx replace <path@vN> <range> [--start TEXT] [--end TEXT]
tx replace <path@vN> --block <kind>:<line> [--match TEXT]
tx insert <path@vN> before:N|after:N [--match TEXT] [--raw]
tx delete <path@vN> <range> [--start TEXT] [--end TEXT]
tx move <path@vN> <range> --to <path@vN> --to-pos before:N|after:N
```

`replace` and `insert` read new text from stdin.
`delete` and `move` also accept block selectors.
Use `--to-match TEXT` to verify a move's destination anchor.

Insert adjusts indentation unless you pass `--raw`.
Pass `--intent TEXT` to record why an edit is necessary.
Pass `--diff` when you need the full edit diff.
The default response shows the changed range and its boundary lines.

A plain path means `@v1` for versioned edit targets.
Use an explicit version from a read response.

## Substitute text

```text
tx sub <pattern> <replacement> <path[@vN]>... [--expect N]
tx sub <pattern> <replacement> <path@vN> --span start..end
```

Substitution uses a regular expression on each line.
It does not change the line count.
Replacement text supports `$1`, `${name}`, and `$$`.
Quote these values in your shell to prevent expansion.

Without `--span`, substitution uses the whole current buffer.
It ignores the target's version in that mode.
`--span` accepts exactly one target.
`--expect N` checks the total substitution count across all targets.

## Apply a batch

```sh
tx batch --intent "change the greeting" <<'EOF'
{
  "ops": [
    {
      "op": "replace",
      "path": "greeting.txt",
      "version": 1,
      "start": 1,
      "end": 1,
      "start_match": "Hello, world.",
      "text": "Hello from tx.\n"
    }
  ]
}
EOF
```

This example expects the original file from [the tutorial][tutorial].
Run it before the tutorial's replacement, not after that replacement.

All operations succeed together in memory, or none apply.
Operations can share a base version.
Later operations rebase across earlier operations in the batch.

Run `tx batch --help` for all operation fields.
The optional top-level `expect_subs` checks the batch's total
substitution count.

## Inspect

```text
tx status [--json | --qf]
tx log [--limit N] [--by <agent>] [--json]
tx agents [--json]
tx stats [--by <agent>] [--json] [--reset]
tx diff [path] [--tx <id>] [--by <agent>] [--qf]
```

`log` returns 20 transactions by default.
`stats` estimates token use from byte counts.
It does not measure a model provider's bill.
`diff --qf` cannot combine with `--tx`.

## Finish or recover

```text
tx undo [tx_id]
tx commit [path...] [--json]
tx export [--patch | --tar <file.tar.gz>] [--by <agent>]
tx reload [path...]
tx shutdown
```

An export without `--tar` prints a unified diff.
Reload discards staged content for the selected files.
Without paths, reload selects all loaded buffers.
Shutdown saves state and stops the workspace daemon.

## Watch, open, and integrate

```text
tx watch [--follow <agent>] [--session <name>]
tx open <path> [--editor <command>] [--line N] [--no-diff]
tx hook [--enforce]
```

See [watch and editor tools](watch.md) and [agent setup](agents.md).

## Exit codes

| Code | Meaning |
| --- | --- |
| `0` | The command succeeded. |
| `2` | An edit conflicted, or a verification check failed. |
| `3` | A request, input, or I/O operation failed. |
| `4` | A staged file changed externally on disk. |

The CLI parser can also return `2` for invalid command-line syntax.
It does this before sending a request to the daemon.
Read the error text to distinguish usage errors from conflicts.

[tutorial]: getting-started.md#create-a-small-workspace
