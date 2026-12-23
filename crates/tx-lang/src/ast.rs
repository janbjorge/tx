use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    pub calls: Vec<Call>,
}

/// `line` is the 1-based program line of the call name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    pub line: usize,
    pub verb: Verb,
}

/// One argument with the 1-based program line of its name. For a path in
/// `files`, it is the line of that path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arg<T> {
    pub line: usize,
    pub value: T,
}

/// The lines of one block, without line ends.
pub type Lines = Vec<String>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verb {
    Replace {
        file: Arg<String>,
        target: Target,
        new: Arg<Lines>,
    },
    Delete {
        file: Arg<String>,
        target: Target,
    },
    Insert {
        file: Arg<String>,
        place: Place,
        new: Arg<Lines>,
    },
    /// `to` is `None` for a move inside one file.
    Move {
        file: Arg<String>,
        target: Target,
        to: Option<Arg<String>>,
        place: Place,
    },
    /// The `replace` of a regular expression. `files` holds at least one path,
    /// and no path twice.
    ReplaceMatches {
        files: Vec<Arg<String>>,
        find: Arg<String>,
        new: Arg<String>,
    },
    Create {
        file: Arg<String>,
        new: Arg<Lines>,
    },
    DeleteFile {
        file: Arg<String>,
    },
    RenameFile {
        file: Arg<String>,
        to: Arg<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Old(Arg<Lines>),
    /// From `start` down to the first `end` below it, both included.
    Span {
        start: Arg<Lines>,
        end: Arg<Lines>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    Before(Arg<Lines>),
    After(Arg<Lines>),
    Top,
    Bottom,
}

impl fmt::Display for Program {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&super::print_calls(self))
    }
}
