# ADR-0008: Prose follows ASD-STE100 Simplified Technical English

Status: Accepted 2026-12-09

## Context

`tx` has prose in ADRs, research notes, `README.md`, `AGENTS.md`,
comments, help text, error messages, and commit messages. Agents write
most of it, and people read it. Long sentences, passive voice, and
synonyms force readers to guess the meaning.

ASD-STE100 is the Simplified Technical English specification from ASD
(Issue 9, January 2025). It defines 53 writing rules and a dictionary
of approximately 900 approved words where each word has one part of
speech and one meaning.

## Decision

All prose in `tx` follows ASD-STE100. This rule applies to ADRs,
research notes, `README.md`, `AGENTS.md`, comments, CLI help text,
error messages, and commit messages:

- Write one topic in each sentence. Keep instructions at 20 words or
  fewer, descriptions at 25 words or fewer, and paragraphs at 6
  sentences or fewer.
- Use the active voice and simple tenses (past, present, future). Write
  instructions in the imperative.
- Use one word for one meaning. Do not use synonyms for variety.
- Keep articles and "that"; do not write telegraphic sentences in
  persisted docs or error messages.
- Wrap markdown at 78 columns and do not use em dashes.

Code, commands, paths, flag names, and quoted external text keep their
exact words. STE applies only to the prose around them. Code
identifiers follow ADR-0007.

Rejected alternatives:

- Informal "plain English" with no standard: each writer interprets
  "plain" differently.
- A custom project word list: adds maintenance cost when ASD-STE100
  already exists.

## Consequences

- Error messages, help text, and ADRs stay short, clear, and easy for
  both humans and agents to parse.
- Sentences sound more direct and less conversational than general
  prose.
- Review enforces the rule because no automated script validates the
  full STE dictionary.
