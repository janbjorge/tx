# Keep agent edits in tx

Optional hooks block direct edit tools on existing files so changes stay in
`tx`.
The snippets below configure edit events only, not `SessionStart` or `Stop`.

## Enforcement modes

- Set `TX_ENFORCE=1` to activate `tx hook`, or use `tx hook --enforce` for
  always-on enforcement.
- Put `tx` on `PATH`. Configure hooks at project or user scope.
- The hook allows new-file creation, files `tx` cannot load, and files
  outside the workspace root (`--root`, `TX_ROOT`, or nearest `.tx/` at or
  above payload `cwd`). Outside a workspace, the hook blocks nothing.
- The hook checks `notebook_path` alongside standard path fields.
- The hook allows edits below `.git/` and `.claude/`, because `tx` does not
  write there.
- Hooks do not block shell writes. Pair hooks with editing instructions.

## SessionStart and Stop hooks

Both run with or without `TX_ENFORCE=1`.

- `SessionStart` (`sessionStart` in Cursor): injects short `tx` workflow
  rules on startup, resume, clear, and compact, but only when it finds a
  workspace. Outside a workspace it prints nothing. Records the newest
  transaction id in workspace state.
- `Stop` (`stop` in Cursor): checks staged edits for the stopping actor
  (`TX_AGENT`/`--agent`, else `session-<8 chars>`, else `agent`). Other
  actors' staged edits do not block it.
- When staged edits remain, `Stop` tells the agent to run `tx commit`,
  `tx reload` if stale, or `tx commit --all <path>` if another actor also
  staged that file.
- If `stop_hook_active` is true, `Stop` allows exit so a failing commit
  cannot loop. Otherwise it reports files committed by that actor since
  `SessionStart` (or nothing without `SessionStart` or a session id).
- Omit `Stop` if your workflow leaves edits staged for human review.

## Claude Code (`.claude/settings.json` or `~/.claude/settings.json`)

The `tx` plugin configures the edit, `SessionStart`, and `Stop` hooks:

```sh
claude plugin marketplace add janbjorge/tx
claude plugin install tx@tx
```

The plugin does not install `tx`. Put `tx` on `PATH` first.
To configure only the edit hook, use this snippet instead:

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

OpenCode uses TypeScript plugins. This example implements the edit guard
only.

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

## Pi (`.pi/extensions/enforce-tx.ts`)

Pi auto-discovers project extensions from `.pi/extensions/`. The extension
delegates to `tx hook --enforce` so its edit guard stays in step with the
Rust hook: it blocks native `edit` and `write` calls on existing,
tx-loadable files inside the workspace root. New files and files outside the
workspace stay allowed.
It also injects tx's workflow rules into the system prompt so a blocked
model knows the notation.

```ts
import { type ExtensionAPI } from "@earendil-works/pi-coding-agent";
import { spawnSync } from "node:child_process";

export default function (pi: ExtensionAPI) {
  pi.on("tool_call", (event, ctx) => {
    if (event.toolName !== "edit" && event.toolName !== "write") return;
    const path = (event.input as { path?: string }).path;
    if (!path) return;

    const result = spawnSync("tx", ["hook", "--enforce"], {
      input: JSON.stringify({
        tool_name: event.toolName,
        tool_input: { file_path: path },
        cwd: ctx.cwd,
      }),
      encoding: "utf8",
    });

    if (result.status === 2) {
      return { block: true, reason: result.stderr.trim() };
    }
  });

  let context: string | null | undefined;
  pi.on("before_agent_start", (event, ctx) => {
    if (context === undefined) {
      context = null;
      const result = spawnSync("tx", ["hook"], {
        input: JSON.stringify({ hook_event_name: "SessionStart", cwd: ctx.cwd }),
        encoding: "utf8",
      });
      try {
        const parsed = JSON.parse(result.stdout || "null") as {
          hookSpecificOutput?: { additionalContext?: string };
        };
        context = parsed?.hookSpecificOutput?.additionalContext ?? null;
      } catch {
        context = null;
      }
    }
    if (context) {
      event.systemPromptOptions.sections.tx_workflow = context;
    }
  });
}
```