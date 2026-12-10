# Review changes before they reach your files

When an agent edits your project, its work can reach disk before you
understand the change.
You must then review files that already contain unfinished work.
Several agents can make this harder when they edit the same file.

`tx` gives that work a separate staging area.
An agent prepares changes there while your working files stay unchanged.
You can review the result or undo the latest staged transaction.
You can also ask for another change.
When the files are ready, `tx commit` writes them to disk.

`tx` is a local text file editor for people and coding agents.
It works with source code, configuration, and documentation.
You do not need a different editing tool for each language.

## Review one task as a whole

Suppose an agent must update a setting and the documentation that explains
it.
With direct file edits, you may see one file change before the other.
With `tx`, the agent can stage both changes for one review.
You can read the diff without first accepting those changes on disk.

This also helps when you edit files yourself.
You can prepare a change, inspect it, and decide whether to keep it.
The [first-edit guide](getting-started.md) demonstrates this with a small
text file.

## Follow several agents without opening every file

Suppose one agent updates a function while another updates a different
part of the same file.
An earlier edit can move the lines that the second agent read.
`tx` uses file versions to adjust those line numbers across unrelated
changes.
If the versioned edits overlap, it rejects the later edit.

You can keep `tx watch` open to follow the work.
Transactions record an agent name and a reason for the change.
These records help you connect the diff to the task you requested.
The [agent guide](agents.md) explains shared work and the commit step.

## Keep your build, editor, and Git workflow

`tx` sits between preparing a text change and writing it to disk.
It does not replace your editor, test runner, or Git history.
After a `tx commit`, use the same build and test commands as before.
Create a Git commit when the tested work is ready for history.

You can also export a patch without replacing the staged source files.
This lets another person review or apply the work in a different workspace.
The [workflow guide](workflow.md) covers review, undo, testing, and export.
The [editor guide](watch.md) shows how to inspect staged text in familiar
tools.

## Know when tx helps

`tx` helps when you need control over when prepared edits reach disk.
It also helps agents share line-based edits in one local workspace.
For a small direct edit, your usual editor may be enough.
For isolated branches or work across machines, Git still handles that work.

The separation has a cost: builds and tests cannot see staged text.
You must commit the required files before those tools can test the result.
`tx` checks where an edit applies, not whether the code is correct.
A commit is atomic per file, not across a set of files.
Read [limits and guarantees](limits.md) before relying on these boundaries.

## Start with the result you need

To see the complete cycle, follow [install and try tx](getting-started.md).
To use it with an agent, start with [work with coding agents](agents.md).
If a command rejects a change, use [recovery](recovery.md) to understand why.

The [buffer model](concepts.md) explains versions and transactions when you
need that detail.
The [command reference](commands.md) provides syntax for daily use.
The [architecture guide](architecture.md) explains the implementation.

These pages describe the `main` branch.
Use `tx <command> --help` for the flags in your installed version.
