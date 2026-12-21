# Work with coding agents

An agent can prepare edits while your files on disk stay untouched.
You review the whole task and then decide what reaches disk. See
[why your editor still shows the old text](concepts.md#why-your-editor-still-shows-the-old-text).

## Give the agent a clear task

Say what result you want and how to deliver it:

> Update the timeout setting and its documentation through `tx`.
> Keep the changes staged so I can review them before commit.
> Explain what changed and which checks still need to run.

For a complete fix, ask the agent to test with `tx run`.
Then ask it to commit only the files that pass; see
[test staged edits, then commit what passes](workflow.md#test-staged-edits-then-commit-what-passes).
A passing check does not prove that the change is correct. See
[limits](limits.md).

Give the agent the [bundled skill][skill] or [agent index][index].
The agent uses the CLI directly and needs no MCP server.
To install it, run `npx skills add janbjorge/tx -g`; see
[install](getting-started.md#install).

## Share the same workspace

Agents see the same staged work only inside one workspace root.
Run `tx init` once in the workspace directory.
It refuses a directory that already has `.tx/`.
Other agents find the root as described in
[global options](commands.md#global-options).

Name each agent so you can tie changes to tasks:

```sh
export TX_AGENT=worker-a   # in the second shell: worker-b
```

`--agent <name>` sets the actor for one command.
Subagents share their parent's session, so name each one.
A name labels transactions; it does not reserve a file.

## Let agents handle coordinates

You do not track line numbers.
The agent finds text with `tx find` and reads it with `tx peek`.
It keeps the returned `path@vN`.
It writes a `tx exec` program with text anchors.
The program has a short `--intent` that gives the reason, such as
"use the configured timeout".
The `OK` reply confirms the edit and gives the new version.

When another agent edits the same file, `tx` shifts the saved
coordinates. If the edits overlap, `tx` rejects the program with exit code
`4`. The agent then reads the lines again and checks the other
transaction's intent.
[Versions](concepts.md#why-line-numbers-need-a-version) and
[conflicts](exec.md#versions-and-conflicts) explain the checks.

`tx` edits existing files.
A new file needs a `create` statement; see the
[file limits](limits.md#new-files-use-a-create-statement).

## Keep related changes together

A configuration change and its documentation often belong in one review.
The agent reads all targets first, then sends one `tx exec` program with
one statement per change.
All statements apply together or not at all; see the
[edit program guide](exec.md#plan-for-one-request).
A `sub` statement can update several files; see [`sub`](exec.md#sub).

## Review shared work and choose the commit step

Run `tx watch` to follow the task live.
Use `tx watch --follow worker-a` for one agent and `tx agents` for a
summary. See the
[watch guide](watch.md#open-the-live-view).

A commit refuses a file that also holds another agent's staged changes.
`tx commit --all <path>` writes them all; see
[finish or recover](commands.md#finish-or-recover).
Decide who writes shared files.

At handoff, the agent states the result and the reason for it.
It says whether the work is staged, on disk, or a patch.
It lists the checks it ran and the checks it could not run.

## Add enforcement only if you need it

Optional [enforcement hooks][hooks] redirect supported existing-file edit
tools to `tx` when `TX_ENFORCE=1`.
Configure the hook for your host before you enable it.
The hooks do not block every disk write: new files and shell commands
stay allowed.
A separately configured stop hook asks the agent to commit before
finishing.
Use edit hooks alone when the handoff must leave changes staged.

[skill]: https://github.com/janbjorge/tx/blob/main/.agents/skills/tx/SKILL.md
[index]: https://github.com/janbjorge/tx/blob/main/llms.txt
[hooks]: https://github.com/janbjorge/tx/blob/main/.agents/skills/tx/references/hooks.md
