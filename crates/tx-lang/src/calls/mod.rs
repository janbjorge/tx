//! Syntax tree, parser, printer and help text of the call notation of
//! `tx exec`. A program looks like Python, and nothing runs it.

mod ast;
mod parse;
mod print;
mod reference;

#[cfg(test)]
mod fuzz_tests;
#[cfg(test)]
mod tests;

pub use ast::{Arg, Call, Lines, Place, Program, Target, Verb};
pub use parse::parse;
pub use print::{block_lines, line_argument, print_calls};
pub use reference::reference;
