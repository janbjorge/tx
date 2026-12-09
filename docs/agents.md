# Coordinate agents

Parallel agents need a shared view of file versions.
`tx` gives each workspace one daemon and one transaction log.
Non-overlapping edits can share a file without replacing each other.

## Use one workspace root

Set the same absolute root in each agent's shell:

```sh
export TX_ROOT=/absolute/path/to/project
```

By default, `tx` uses the current directory.
It does not search parent directories for a Git root.
Different roots create separate daemon workspaces.

## Give each agent a name

In the first agent's shell:

```sh
export TX_AGENT=worker-a
```

In the second agent's shell:

```sh
export TX_AGENT=worker-b
```

You can also pass `--agent <name>` to a command.
An agent name labels transactions.
It does not grant exclusive access to a file.

## Keep versions with coordinates

1. Use `tx find` to locate the target.
2. Use `tx peek` to read the required lines.
3. Keep the returned `path@vN` with those line numbers.
4. Submit the edit with anchors and a short `--intent`.
5. Use the `OK` response as confirmation.

An unrelated edit can move your target.
`tx` rebases your coordinates through later changes.
An overlapping edit returns a conflict instead.
Use the returned version and viewport to prepare a new edit.

The [buffer model](concepts.md) explains these checks.

## Group related changes

Use `tx batch` when several operations must succeed together.
All operations apply to staged buffers, or none apply.

Use `tx sub` for a text substitution across files:

```sh
tx sub 'old_name' 'new_name' src/main.rs src/lib.rs --expect 4 \
  --intent "use the new name"
```

This example requires four substitutions across the two files.
A missing match in either file rejects the transaction.
This operation is textual. It does not resolve symbols.

Without `--span`, `sub` searches current buffer content and ignores `@vN`.
Use a versioned target with `--span` when you need version-based checks.

## Assign the commit step

Choose who commits shared files.
A file commit writes changes from every agent that edited that file.
Agent filters on `diff` and `log` do not isolate commits.

Use `tx watch --follow worker-a` to follow one agent.
Use `tx agents` to see activity across agents.

## Give an agent the instructions

The repository includes an [agent skill][skill] and an [agent index][index].
The skill describes the core workflow and recovery steps.
The installed CLI also provides exact help:

```sh
tx --help
tx batch --help
```

Optional [enforcement hooks][hooks] redirect existing-file edit tools to
`tx`. Enable them with `TX_ENFORCE=1` after you configure your agent host.
The hooks do not replace the workflow instructions.

[skill]: https://github.com/janbjorge/tx/blob/main/.agents/skills/tx/SKILL.md
[index]: https://github.com/janbjorge/tx/blob/main/llms.txt
[hooks]: https://github.com/janbjorge/tx/blob/main/.agents/skills/tx/references/hooks.md
