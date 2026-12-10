# Command reference

Use this page when you know the task and need the command syntax.
For a complete review and test cycle, read the [workflow guide](workflow.md).
Run `tx <command> --help` for the exact flags in your installed version.

## Global options

A workspace root determines which staged files and transactions you share.
An actor name identifies your changes in the log.
Set these once in the shell or pass them with each command.

| Option | Environment | Purpose |
| --- | --- | --- |
| `--root <path>` | `TX_ROOT` | Set the workspace root. |
| `--agent <name>` | `TX_AGENT` | Set the transaction actor. |

The root defaults to the current directory, not the nearest Git root.
The actor defaults to `agent`.
Paths in requests are relative to the workspace root.

## Find and read

Use `find` to locate text and `peek` to read the exact target.
Keep the returned buffer version with the line numbers for a later edit.

```text
tx find <regex> [path...] [--max N]
tx peek <path> [N | start..end]
tx peek <path> --block <kind>:<line>
```

`find` returns at most 50 matches by default.
It trims and clips match text, so do not copy that output as file content.
Ranges use one-based line numbers and include both endpoints.
Block kinds are `indent`, `brace`, `bracket`, `paren`, and `para`.
The [buffer model](concepts.md) explains how versions and blocks work.

## Edit

These commands change staged buffers, not the source files on disk.
Use an explicit version from a read response to identify the coordinates.
Add anchors to check that the target contains the expected text.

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
A plain path means `@v1` for versioned edit targets; it does not mean the
latest version.

Pass `--intent TEXT` to explain why an edit is necessary.
The default response shows the changed range and its boundary lines.
Pass `--diff` when you need the full edit diff.
An `OK` response confirms acceptance, but does not check code correctness.

## Substitute text

Use substitution for repeated text changes with a known scope.
It uses a regular expression on each line and does not change the line
count.
It does not resolve symbols across a programming language.

```text
tx sub <pattern> <replacement> <path[@vN]>... [--expect N]
tx sub <pattern> <replacement> <path@vN> --span start..end
```

Replacement text supports `$1`, `${name}`, and `$$`.
Quote these values in your shell to prevent expansion.
Without `--span`, substitution searches the whole current buffer and ignores
the target's version.
`--span` accepts exactly one target and uses version-based range checks.

`--expect N` checks the total substitution count across all targets.
A target with no match or an incorrect expected total rejects the
transaction.
A replacement that changes no line also fails.
See [recovery](recovery.md) before changing a failed expectation.

## Apply a batch

Use a batch when several edits must enter the staging area together.
All operations succeed in memory, or none apply.
This example expects the original file from [the tutorial][tutorial].
Run it instead of the tutorial's replacement, not after it.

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

Operations can share a base version.
Later operations rebase across earlier operations in the batch.
The optional top-level `expect_subs` checks the batch's total substitution
count.
Run `tx batch --help` for the full operation schema.

## Inspect

Use status for the current scope, the log for intent, and a diff for content.
Agent filters help you inspect shared work without changing the commit scope.

```text
tx status [--json | --qf]
tx log [--limit N] [--by <agent>] [--json]
tx agents [--json]
tx stats [--by <agent>] [--json] [--reset]
tx diff [path] [--tx <id>] [--by <agent>] [--qf]
```

`log` returns 20 transactions by default.
`stats` estimates token use from byte counts; it does not measure a model
provider's bill.
The `--qf` option produces editor quickfix output.
`diff --qf` cannot combine with `--tx`.

## Finish or recover

Commit makes staged text available to builds, tests, and other disk tools.
Export creates a patch without committing or clearing staged changes.
Undo and reload change the staging area, with different effects.

```text
tx undo [tx_id]
tx commit [path...] [--json]
tx export [--patch | --tar <file.tar.gz>] [--by <agent>]
tx reload [path...]
tx shutdown
```

Undo reverses only the latest staged transaction, even when you supply an ID.
Commit writes all staged edits in each selected file, regardless of actor.
Without paths, it writes all dirty buffers.
A commit is atomic per file, not across multiple files.

An export without `--tar` prints a unified diff.
The `--tar` path must stay inside the workspace.
An actor-filtered export can still depend on changes from other actors.
Check the receiving base before applying it.

Reload discards staged content for the selected files.
Without paths, it selects all loaded buffers.
A multi-file staged transaction requires all its files in the reload request.
Preserve needed work before reloading, as described in [recovery](recovery.md).
Shutdown saves state and stops the daemon; it does not discard staged work.

## Watch, open, and integrate

Use watch for a live review or open a temporary preview in your editor.
Changes to the preview do not become staged transactions.

```text
tx watch [--follow <agent>] [--session <name>]
tx open <path> [--editor <command>] [--line N] [--no-diff]
tx hook [--enforce]
```

The [watch and editor guide](watch.md) covers keys, previews, and quickfix.
The [agent guide](agents.md) explains optional hooks and shared workspaces.

## Exit codes

Read the error text with the exit code to choose the next action.
An edit conflict and a command-line syntax error can both return `2`.
The parser returns syntax errors before sending a request to the daemon.

| Code | Meaning |
| --- | --- |
| `0` | The command succeeded. |
| `2` | An edit conflicted, or a verification check failed. |
| `3` | A request, input, or I/O operation failed. |
| `4` | A staged file changed externally on disk. |

[tutorial]: getting-started.md#create-a-small-workspace
