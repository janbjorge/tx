# Write documentation for people and agents

People need to understand what `tx` helps them do before they learn its
commands.
Agents need precise instructions for helping people reach those results.
Write the public guide for the person who owns the task.
Keep detailed agent instructions in the bundled skill and agent index.

## Start with the reader's work

Open a page with the problem, the useful result, and where `tx` fits.
Use a concrete situation when it helps explain the value.
For example, show how a person reviews an agent's configuration change
before writing it to disk.
Then explain the commands that make that workflow possible.

Do not assume that a reader knows buffers, rebasing, or SQLite.
Introduce a technical term when the task first needs it.
Explain what the reader will see and what remains unchanged.
State limits near the claims they qualify.

Keep the human and agent roles visible.
The person defines the intended result and the requested delivery state.
The agent prepares the change, checks its work, and explains the result.
Do not add approval steps that the person's request does not require.

## Use prose to connect the steps

Prefer short paragraphs to bullet points and numbered lists.
Explain why one action follows another.
Use headings for distinct tasks, not for every sentence.
Place each command beside its prerequisites and expected result.

A table can help readers compare exact flags, keys, or exit codes.
A code block should contain a command, example input, or useful output.
Do not move ordinary explanation into a table or code block to avoid prose.
Keep the list syntax that mdBook requires in `docs/SUMMARY.md`.

## Give each page one purpose

A tutorial takes a new reader from setup to a complete result.
State the starting conditions and give commands in execution order.
Show the result and explain what the reader can do next.
Avoid optional branches that interrupt the first successful attempt.

A task guide starts with work the reader already needs to do.
Explain the relevant choices, commands, and failure cases.
A reference page supports lookup after the reader understands the task.
Keep full syntax there instead of repeating it throughout the guide.

A concept page explains the model behind behavior that might surprise a
reader.
An architecture page explains responsibilities, dependency direction, and
one request path.
Keep design alternatives in the decision records.

## Follow ASD-STE100

The [prose decision][prose] defines the project rules for ASD-STE100
Simplified Technical English.
Use one topic per sentence, active voice, and simple tenses.
Keep instructions to 20 words and descriptions to 25 words.
Keep paragraphs to six sentences or fewer.
Start instructions with an imperative verb.

Use the same term for the same meaning.
Keep articles and necessary connecting words so the prose reads naturally.
Do not use em dashes.
Wrap Markdown prose at 78 columns.
Use reference-style links for long URLs.

Keep code, commands, paths, flags, and quoted output exact.
Do not change them to satisfy prose rules.
For example, these sentences explain a boundary without changing command
names:

> Run `tx diff` to inspect staged changes.
> Run `tx commit` to write the selected files.

Avoid claims such as "completely safe" or "works with every file."
State the exact guarantee and its boundary.
Separate verified behavior from advice about how to use it.

## Keep terms consistent

A workspace is the root directory with a `.tx/` directory and its staged
state.
A buffer is the staged editable text for one file.
A version gives coordinates a reference point for a read or edit.
A transaction groups accepted staged changes.

Staged text exists in a buffer but not yet on disk.
Commit means writing selected dirty buffers to disk.
An actor is the agent name recorded on a transaction.
`--agent` and `TX_AGENT` set the actor.
A program is the `tx exec` input. Do not call it a script.
Use "undo" for `tx undo`, not "revert" or "reverse".
Use "directory", not "folder". Use "memory", not "RAM".
Use "repository" only for Git. The root of a workspace is not one.

Use "Git commit" for a Git history entry.
Use "atomic per file" when describing disk commits.
Do not imply that filtering a review also filters a commit.

## Keep one source

Edit the public pages in `docs/` and list them in `docs/SUMMARY.md`.
Keep development, release, writing guidance, and ADRs outside the book
navigation and search index.
Keep the README short and link to the detailed guide.
Use relative `.md` links between book pages.
Use full GitHub URLs for repository-only files linked from the book.

Keep the agent skill focused on carrying out the person's task.
Explain how to preserve work, recover from errors, and report the delivery
state.
Keep the skill mirror synchronized with the canonical file.
The public guide should explain these choices without requiring a person
to read agent instructions.

Update the relevant page when code behavior changes.
Run examples against the implementation.
Mark assumptions about versions, files, and prior steps.

## Use diagrams

Use a diagram when its layout explains a relationship better than prose.
Show concrete states, changes, or dependencies that readers need to compare.
Use prose when boxes would only repeat a sentence.

Use SVG diagrams instead of ASCII diagrams.
Give each diagram one message and a clear reading direction.
Label shapes directly and avoid crossed connectors or small legends.
Keep text readable on mobile screens and provide descriptive alternative
text.
Explain important limits in the nearby prose.

## Verify the result

Run the documentation checks and build the site.

```sh
just docs
just docs-build
```

The checks cover source links, navigation, prose layout, and built local
links.
They also test the documentation checker.
They do not certify compliance with the complete ASD-STE100 dictionary.
Review vocabulary, sentence length, active voice, and meaning manually.

For tutorial changes, run `just build` followed by `just docs-examples`.
Preview changed pages at desktop and mobile widths.
Check code blocks, tables, navigation, and search.
Confirm that a new reader can explain the benefit before reaching the
command details.

[prose]: adr/0008-prose-follows-asd-ste100-simplified-technical-english.md
