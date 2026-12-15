/**
 * Enforce tx for existing-file edits in pi.
 *
 * Delegates to tx's own PreToolUse guard (`tx hook --enforce`) so pi blocks
 * exactly what Claude Code and Cursor block: native edit/write on an
 * existing, tx-loadable file inside the workspace root. New files and files
 * outside the workspace stay allowed.
 */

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
}
