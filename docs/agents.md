# Work with coding agents

An agent should help you reach a result that you can understand and check.
With `tx`, it can prepare edits while you keep the original files on disk.
You can review the whole task before those files change.
The agent can also commit and test the work when that fits your request.

Start with one agent and your normal workflow.
Add parallel agents when the task benefits from separate areas of work.
`tx` coordinates edits; it does not choose tasks or resolve design questions.

## Give the agent a clear task

Describe the result you need and how you want the work delivered.
If you want a review before disk writes, say that explicitly.
For example, you can give an agent this instruction:

> Update the timeout setting and its documentation through `tx`.
> Keep the changes staged so I can review them before commit.
> Explain what changed and which checks still need to run.

For a complete fix, you can instead ask the agent to commit the required
files and run the project's tests.
The agent should follow that request without adding an unnecessary approval
step.
A commit makes staged text available to the tests.
It does not prove that the change is correct.

Give the agent the [bundled skill][skill] or [agent index][index].
These describe editing, verification, and recovery.
The agent uses the CLI directly and does not need an MCP server.
In Claude Code, the `tx` plugin installs the skill and the hooks.
Run `claude plugin marketplace add janbjorge/tx`, then
`claude plugin install tx@tx`.

## Share the same workspace

All participants need the same workspace root to see the same staged work.
A workspace root is a directory that contains a `.tx/` directory.
Run `tx init` once in the project directory to make it a workspace root.

```sh
cd /absolute/path/to/project
tx init
```

Each `tx` command uses the nearest `.tx/` directory at or above its
current directory, as Git does with `.git`.
Thus all shells in the project and its subdirectories share one workspace.
A nested `.tx/` directory starts a separate workspace.
Outside a workspace, a `tx` command fails with exit code 2.

To use a root from a different directory, set `TX_ROOT` or pass `--root`.
Replace this example path with your project directory.

```sh
export TX_ROOT=/absolute/path/to/project
```

`tx init` refuses a directory that already has a `.tx/` directory.
An older `tx` kept its state in `~/.cache/tx`.
If that state exists for the directory, `tx init` copies it into `.tx/`.

Give each agent a name so you can connect its changes to its task.
In the first agent's shell, set its identity.

```sh
export TX_AGENT=worker-a
```

In the second agent's shell, use a different name.

```sh
export TX_AGENT=worker-b
```

The `--agent <name>` option also sets the actor for a command.
Without a name, each Claude Code session gets `session-` and the first 8
characters of its session id.
Subagents share the session of their parent, so give each one a name.
An agent name labels transactions; it does not reserve a file.
A bare `tx undo` refuses to revert another agent's transaction.

## Let agents handle coordinates

You should not need to track line numbers for the agent.
The agent locates the target with `tx find` and reads it with `tx peek`.
It keeps the returned `path@vN` together with those line numbers.
The agent writes a `tx exec` program with text anchors and a short
`--intent`.

For example, an intent such as "use the configured timeout" explains the
reason for a change.
An intent such as "edit lines" does not help you review it.
The `OK` response confirms acceptance and reports the new version.
The agent does not need another read only to confirm that success.

If another edit moves the target, `tx` adjusts the saved coordinates.
If a later change overlaps the versioned target, `tx` rejects the edit.
The agent should read the returned lines and check the other transaction's
intent before preparing a new edit.
A text anchor has no version.
For a text anchor, `tx` checks from the last read of that agent.
A `tx peek` or a `tx find` match counts as a read.
If a read leaves out a line that another agent changed, `tx` keeps the
earlier read.
If another agent changed the target after that read, `tx` rejects the
edit with exit code `2`.
The edits of the agent itself do not cause this conflict.
Without a read, `tx` checks from the version that it loaded from disk.
It should ask you only when the intended result remains unclear.
The [buffer model](concepts.md) explains the checks behind this behavior.

`tx` edits existing files.
For a new file, the agent stages a `create` statement in `tx exec`.
The [file limits](limits.md#new-files-use-a-create-statement) explain
this.

## Keep related changes together

A configuration change and its documentation often belong in one review.
The agent writes one `tx exec` program with a statement for each change.
All statements succeed together in staged buffers, or none apply.
This does not make the later disk commit atomic across files.

Planning also saves round trips.
The agent reads all targets first, then sends one program for the change.
That takes one request instead of one request for each edit.
The [edit program guide](exec.md#plan-for-one-request) explains how.

For a repeated text change, a `sub` statement can update several files.
This example requires four substitutions across the two named files.

```sh
tx exec --intent "use the new name" <<'TX'
sub
  file
    | src/main.rs
    | src/lib.rs
  target
    | all lines
  find
    | old_name
  with
    | new_name
  expect
    | 4
end
TX
```

A wrong count in either file rejects the program.
The substitution is textual; it does not resolve programming-language
symbols.
The `expect` line is always necessary.

## Review shared work and choose the commit step

Use `tx watch` to follow the task as it develops.
To follow one agent, run `tx watch --follow worker-a`.
Use `tx agents` for a summary across agents.
The [watch guide](watch.md) explains the view and editor previews.

Decide who writes the shared files as part of the task.
A commit refuses a file that also holds staged changes of another agent.
`tx commit --all <path>` writes the changes of every agent in that file.
Before a commit, check that the selected files contain the work you intend
to test.

At handoff, the agent should explain the result and the reason for the
change.
It should state whether the work remains staged, reached disk, or became
a patch.
It should report the checks it ran and any checks it could not run.

## Add enforcement only if you need it

Instructions may be enough for your agent host.
Optional [enforcement hooks][hooks] redirect supported existing-file edit
tools to `tx` when `TX_ENFORCE=1`.
Configure the hook for your host before enabling it.

These hooks do not block every possible disk write.
New-file creation remains allowed, and shell commands can still write files.
The hooks support the workflow instructions; they do not replace them.
A separately configured stop hook asks the agent to commit before finishing.
Use edit hooks alone when the handoff must leave changes staged for review.
Run `tx <command> --help` for the flags supported by your installed version.

[skill]: https://github.com/janbjorge/tx/blob/main/.agents/skills/tx/SKILL.md
[index]: https://github.com/janbjorge/tx/blob/main/llms.txt
[hooks]: https://github.com/janbjorge/tx/blob/main/.agents/skills/tx/references/hooks.md
