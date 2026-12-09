# Write documentation

Readers need the reason for a feature before they need its flags.
Start with the problem and the expected result.
Then explain how to get that result.

## Give each page one purpose

Use this order for a task guide:

1. State why the task matters in one short paragraph.
2. State the prerequisites.
3. Give the steps in execution order.
4. Show the expected result.
5. Explain relevant failure cases.
6. Link to deeper concepts or reference material.

Keep tutorials separate from complete command references.
Explain architecture through responsibilities, dependency direction, and
one request path.
Keep design alternatives in the decision records.

## Follow ASD-STE100

The project uses ASD-STE100 Simplified Technical English.
The [prose decision][prose] defines the project rules.

- Use one topic per sentence.
- Keep instructions to 20 words or fewer.
- Keep descriptions to 25 words or fewer.
- Keep paragraphs to six sentences or fewer.
- Use active voice and simple tenses.
- Start instructions with an imperative verb.
- Use the same term for the same meaning.
- Keep articles and necessary connecting words.
- Do not use em dashes.
- Wrap Markdown prose at 78 columns.

Do not change code, commands, paths, or quoted output to satisfy prose
rules. Put long URLs in reference-style link definitions.
Keep technical names exact.

For example:

> Run `tx diff` to inspect staged changes.
> Run `tx commit` to write the selected files.

Avoid claims such as "completely safe" or "works with every file."
State the exact guarantee and its boundary.

## Keep terms consistent

| Term | Meaning |
| --- | --- |
| Workspace | The root directory and its daemon-managed state. |
| Buffer | The daemon's editable text for one file. |
| Version | The coordinate reference for a buffer read or edit. |
| Transaction | A group of accepted staged changes. |
| Staged | Present in the buffer, but not yet committed to disk. |
| Commit | Write selected dirty buffers to disk. |
| Export | Produce a patch without replacing staged source files. |
| Actor | The agent name recorded on a transaction. |

Use "Git commit" when you mean a Git history entry.
Use "atomic per file" when you describe disk commits.

## Keep one source

Edit pages in `docs/`.
List only public guide pages in `docs/SUMMARY.md`.
Keep development, release, writing guidance, and ADRs in the repository.
Do not add these documents to the book navigation or search index.

Keep the repository README short.
Link to the detailed guide instead of copying it.
Link to repository-only files with their full GitHub URLs.
Use relative `.md` links for other book pages.

Update the relevant page when code behavior changes.
Run examples against the implementation.
Mark assumptions about versions, files, and prior steps.

## Draw one idea at a time

Use a diagram when its layout explains a relationship better than prose.
Show concrete states, changes, or dependencies that readers need to compare.
Use prose when a diagram only repeats a sentence in boxes.

Use SVG diagrams instead of ASCII diagrams.
Give each diagram one message and a clear reading direction.
Label the shapes directly. Avoid crossed connectors and small legends.
Keep text readable on mobile screens and provide descriptive alternative text.
Explain important limits in the nearby prose.

## Verify the result

```sh
just docs
just docs-build
```

The checks cover source links, book navigation, prose layout, and built
local links. They also test the documentation checker.
They do not certify compliance with the complete ASD-STE100 dictionary.

Review vocabulary, sentence length, active voice, and meaning manually.
Preview changed pages at desktop and mobile widths.
Check code blocks, tables, navigation, and search.

[prose]: adr/0008-prose-follows-asd-ste100-simplified-technical-english.md
