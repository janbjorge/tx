//! Syntax tree, parser, and canonical printer for the `tx exec` notation.
//!
//! The crate is pure: it holds no I/O and no regular-expression engine.

#![expect(
    clippy::result_large_err,
    reason = "a diagnostic exists only on the error path; boxing it adds noise to every parse step"
)]

mod ast;
mod diagnose;
mod diagnostic;
mod lines;
mod parse;
mod print;
mod reference;
mod refield;
mod statement;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod brace_tests;

#[cfg(test)]
mod closer_tests;
#[cfg(test)]
mod field_tests;

#[cfg(test)]
mod fuzz_tests;

pub use ast::{BlockKind, FileRef, Place, Program, Scope, Statement, Target, Verb};
pub use diagnostic::{Diagnostic, render_rejection, render_with_notes};
pub use parse::{Parsed, parse, parse_mapped, parse_noted};
pub use reference::reference;

/// The lines of one field of a statement, in the one spelling that the
/// parser accepts. An error of another crate shows a field with it.
#[must_use]
pub fn field_lines(name: &str, values: &[&str]) -> Vec<String> {
    print::pad_lines(print::field_lines(name, values))
}
