# Keep supported agent edits in tx

An agent host may provide direct file-edit tools alongside its shell.
If the agent uses those tools, its changes can bypass the staging area.
The optional hooks below redirect supported existing-file edits to `tx`.
They help maintain the workflow without changing how you review the result.

## Choose when to enforce the workflow

Configure the example for your host, then set `TX_ENFORCE=1` in its shell.
The `tx hook` command blocks supported existing-file edit tools in that mode.
Without the variable, edit events pass through unchanged.
Use `tx hook --enforce` if the configured hook must always enforce edits.
The `tx` binary must be on the host's `PATH`.
The same configuration can work at project or user scope.

New-file creation remains allowed because `tx` edits existing files only.
The hook also allows a file that `tx` refuses to edit.
This includes a file outside the workspace root.
It also includes a file that `tx` cannot load.
The workspace root is `--root`, `TX_ROOT`, or the nearest directory at or
above the `cwd` in the host payload that has a `.tx/` directory.
Outside a workspace, the hook blocks nothing.
The hook reads `notebook_path` as well as the other path fields.
These hooks do not block every possible disk write, including shell writes.
Give the agent the editing instructions as well as the hook configuration.

## Understand session-start and stop events

The examples below configure edit events, not session-start or stop events.
If you register `tx hook` for `SessionStart` (`sessionStart` in Cursor), it
injects short `tx` workflow rules into the agent context on startup, resume,
clear, and compact.
That injection runs with or without `TX_ENFORCE=1`.

If you also register `tx hook` for `Stop` events, it checks for staged work.
That check runs with or without `TX_ENFORCE=1`.
When staged edits remain, it tells the agent to run `tx commit`.
With an actor name, the command lists only that actor's files.
Only the edits of the stopping actor count.
That actor is `TX_AGENT` or `--agent`, else the Claude Code session actor
(`session-` and the first 8 characters of the session id), else `agent`.
Staged edits of other actors do not block that agent.
The message names `tx reload` for a commit that fails as stale.
It also covers a commit that refuses a file with staged edits of other actors.
The agent lets those actors commit first, or runs `tx commit --all <path>`.
If the host sets `stop_hook_active`, the agent already continued once.
The hook then allows the stop, so a failing commit cannot loop forever.
Otherwise, it reports the files that this session committed through `tx`.
With an actor name, it reports only the files of that actor.
On `SessionStart`, the hook records the newest transaction id for the session.
It reads that id from the workspace state.
The report counts only the committed transactions after that id.
Without a `SessionStart` hook, or without a session id, it reports nothing.
The hook finds the workspace from `--root` or `TX_ROOT`.
If neither is set, it uses the nearest directory at or above the `cwd` in
the host payload that has a `.tx/` directory.

A stop hook therefore conflicts with a handoff that intentionally leaves
changes staged for human review.
Use the edit hook alone for that workflow.
The OpenCode example below implements only the edit guard.

## Claude Code (`.claude/settings.json` or `~/.claude/settings.json`)

```json
{
  "hooks": {
    "PreToolUse": [
      {
        "matcher": "Edit|Write|MultiEdit|NotebookEdit",
        "hooks": [
          {
            "type": "command",
            "command": "tx hook"
          }
        ]
      }
    ]
  }
}
```

## Cursor (`.cursor/hooks.json` or `~/.cursor/hooks.json`)

```json
{
  "version": 1,
  "hooks": {
    "preToolUse": [
      {
        "matcher": "Write|StrReplace|Edit",
        "command": "tx hook"
      }
    ]
  }
}
```

## Codex CLI (`.codex/hooks.json` or `~/.codex/hooks.json`)

Project hooks run only after you trust the project in Codex.

```json
{
  "hooks": {
    "PreToolUse": [
      {
        "matcher": "Edit|Write",
        "hooks": [
          {
            "type": "command",
            "command": "tx hook",
            "timeout": 10
          }
        ]
      }
    ]
  }
}
```

## Gemini CLI (`.gemini/settings.json` or `~/.gemini/settings.json`)

```json
{
  "hooks": {
    "BeforeTool": [
      {
        "matcher": "write_file|replace",
        "hooks": [
          {
            "name": "enforce-tx",
            "type": "command",
            "command": "tx hook",
            "timeout": 10000
          }
        ]
      }
    ]
  }
}
```

## GitHub Copilot CLI (`.github/hooks/enforce-tx.json`)

```json
{
  "version": 1,
  "hooks": {
    "preToolUse": [
      {
        "type": "command",
        "bash": "tx hook",
        "timeoutSec": 10
      }
    ]
  }
}
```

## OpenCode (`.opencode/plugins/enforce-tx.ts`)

OpenCode uses TypeScript plugins instead of JSON shell hooks.

```ts
import { existsSync } from "node:fs";

const EDIT_TOOLS = new Set(["edit", "write"]);

export const EnforceTx = async () => ({
  "tool.execute.before": async (input: any, output: any) => {
    if (process.env.TX_ENFORCE !== "1") return;
    if (!EDIT_TOOLS.has(input.tool)) return;
    const path = output.args?.filePath ?? output.args?.path;
    if (path && !existsSync(path)) return;
    throw new Error(
      "Blocked by TX_ENFORCE=1: use tx (tx peek, tx exec, tx commit)."
    );
  },
});
```