/**
 * Enforce tx for existing-file edits in pi.
 *
 * Delegates to tx's own PreToolUse guard (`tx hook --enforce`) so pi blocks
 * exactly what Claude Code and Cursor block: native edit/write on an
 * existing, tx-loadable file inside the workspace root. New files and files
 * outside the workspace stay allowed.
 *
 * Also injects tx's workflow rules into the system prompt, sourced from
 * `tx hook` (SessionStart) so the text never drifts from the Rust source.
 * Without them, a blocked model does not know the tx notation and flails.
 */

import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import { spawnSync } from "node:child_process";
import { homedir } from "node:os";

export default function (pi: ExtensionAPI) {
  pi.on("tool_call", (event, ctx) => {
    if (event.toolName !== "edit" && event.toolName !== "write") return;
    const path = (event.input as { path?: string }).path;
    if (!path) return;

    const result = spawnSync("tx", ["hook", "--enforce"], {
      input: JSON.stringify({
        tool_name: event.toolName,
        // pi drops a leading "@" and expands "~" before it writes.
        tool_input: {
          file_path: path.replace(/^@/, "").replace(/^~(?=$|\/)/, homedir()),
        },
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
