//! Syntax tree, parser, printer and help text of the call notation of
//! `tx exec`. A program looks like Python, and nothing runs it.
//!
//! The crate is pure: it holds no I/O and no regular-expression engine.

#![expect(
    clippy::result_large_err,
    reason = "a diagnostic exists only on the error path; boxing it adds noise to every parse step"
)]

mod ast;
mod diagnostic;
mod parse;
mod print;
mod reference;

#[cfg(test)]
mod diagnostic_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod fuzz_tests;

pub use ast::{Arg, Call, Lines, Place, Program, Target, Verb};
pub use diagnostic::{Diagnostic, render_rejection};
pub use parse::parse;
pub use print::{block_lines, line_argument, print_calls};
pub use reference::{call_page, reference};
