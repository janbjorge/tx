//! Syntax tree, parser, and canonical printer for the `tx exec` notation.
//!
//! The crate is pure: it holds no I/O and no regular-expression engine.

mod ast;
mod diagnose;
mod lines;
mod parse;
mod print;
mod reference;

#[cfg(test)]
mod tests;

pub use ast::{
    BlockKind, FileRef, Help, ParseError, ParseFailure, Place, Program, Scope, Statement, Target,
    Verb,
};
pub use parse::parse;
pub use reference::reference;
