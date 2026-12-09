# ADR-0008: Prose follows ASD-STE100 Simplified Technical English

Status: Accepted 2026-12-09; revised 2026-12-09

## Context

Readers need clear prose with consistent terms. Long sentences, passive
voice, and unnecessary synonyms make meaning difficult to determine.
Agents write much of the project's prose, but people must understand it.

ASD-STE100 defines Simplified Technical English. Issue 9 dates from
January 2025. It contains 53 writing rules and approximately 900 approved
words. Each approved word has a defined part of speech and meaning.

## Decision

All prose in `tx` follows ASD-STE100. This includes documentation,
research notes, `README.md`, `AGENTS.md`, comments, CLI help text, error
messages, and commit messages.

- Write one topic in each sentence.
- Keep instructions to 20 words or fewer.
- Keep descriptions to 25 words or fewer.
- Keep paragraphs to six sentences or fewer.
- Use the active voice.
- Use simple past, present, or future tenses.
- Write instructions in the imperative.
- Use one word for one meaning.
- Do not use synonyms for variety.
- Keep articles and necessary uses of "that".
- Do not use telegraphic sentences in stored documents or error messages.
- Wrap Markdown prose at 78 columns.
- Do not use em dashes.

Keep code, commands, paths, flag names, and quoted external text exact.
STE applies to the prose around these elements. Code identifiers follow
ADR-0007.

Rejected alternatives:

- Informal "plain English" without a standard lets each writer define
  "plain" differently.
- A custom project word list adds maintenance work. ASD-STE100 already
  provides a shared standard.

## Consequences

- Error messages, help text, and ADRs use short sentences and consistent
  terms for people and agents.
- Sentences sound more direct and less conversational than general prose.
- Review checks compliance. No project script validates the complete STE
  dictionary.
