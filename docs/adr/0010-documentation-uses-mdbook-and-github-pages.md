# ADR-0010: Documentation uses mdBook and GitHub Pages

Status: Accepted 2026-12-09; revised 2026-12-09

## Context

The README introduces `tx`, but it cannot hold every guide and reference.
Decision records explain design choices without teaching the full
workflow.
Readers need the reason for `tx` before command details and architecture.

The documentation needs navigation, search, and static hosting.
The repository already uses Rust and GitHub Actions.

## Decision

Use mdBook to build Markdown from `docs/`.
Use `docs/SUMMARY.md` to define the reading order.
Publish the generated site through GitHub Pages with an Actions workflow.

Start with why `tx` exists.
Follow with a complete first edit, task guides, reference material, and
architecture.
Keep contributor guidance and ADRs in the repository, outside the book.
Use SVG diagrams that each explain one idea.
Keep the README as a short repository entry point.

Apply ADR-0008 to all documentation.
Use automated checks for links, navigation, and prose layout.
Use human review for full ASD-STE100 compliance.

Pin the mdBook version in the workflow and installation instructions.
Build and check pull requests without deployment permissions.
Deploy only from `main`.
The published pages describe `main`.

Rejected alternatives:

- A README-only guide cannot provide clear navigation for this scope.
- A custom site generator duplicates search and navigation features.
- A JavaScript documentation framework adds a separate package toolchain.

## Consequences

- Markdown remains readable in the repository and on the published site.
- Authors can preview the same build locally.
- Existing decision records remain the source of design rationale.
- Documentation changes need a successful site build before deployment.
- The site does not provide separate documentation for each release.
