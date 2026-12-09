# Opt-in enforcement hooks

Set `TX_ENFORCE=1` in your shell to block built-in file-edit tools on
existing files and redirect agents to `tx`. Without `TX_ENFORCE=1`,
`tx hook` exits `0` immediately (pass `tx hook --enforce` to always enforce).

New-file creation stays allowed because `tx` edits existing files only.
Because `tx` is on `PATH`, the same config works in project or user scope.

`tx hook` also answers `Stop` events, with or without `TX_ENFORCE=1`. If
staged edits remain in RAM, it tells the agent to run `tx commit`.
Otherwise it reports the files that the session modified.

## Claude Code (`.claude/settings.json` or `~/.claude/settings.json`)

```json
{
  "hooks": {
    "PreToolUse": [
      {
        "matcher": "Edit|Write|MultiEdit",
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
      "Blocked by TX_ENFORCE=1: use tx (tx peek, tx replace, tx commit)."
    );
  },
});
```