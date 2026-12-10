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
mod statement;

#[cfg(test)]
mod tests;

pub use ast::{
    BlockKind, FileRef, Help, ParseFailure, Place, Program, Scope, Statement, Target, Verb,
};
pub use diagnostic::{Diagnostic, Note, render_rejection};
pub use parse::parse;
pub use reference::reference;
