use std::fmt;

use crate::diagnostic::{Diagnostic, render_with_notes};
use crate::print::is_inline;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    pub statements: Vec<Statement>,
}

/// `line` is the 1-based program line of the statement's opening line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statement {
    pub line: usize,
    pub verb: Verb,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verb {
    Replace {
        files: Vec<FileRef>,
        target: Target,
        with: Vec<String>,
    },
    Delete {
        files: Vec<FileRef>,
        target: Target,
    },
    Insert {
        files: Vec<FileRef>,
        place: Place,
        with: Vec<String>,
        /// True when `with` has lines that came as written, with no margin.
        /// Only then does the executor check their depth against the place.
        as_written: bool,
    },
    /// `files` holds exactly one path: the parser rejects several.
    Move {
        files: Vec<FileRef>,
        target: Target,
        to_file: FileRef,
        to_place: Place,
    },
    Sub {
        files: Vec<FileRef>,
        scope: Scope,
        find: String,
        with: String,
        expect: usize,
    },
    /// `files` holds exactly one path: the parser rejects several.
    Create {
        files: Vec<FileRef>,
        with: Vec<String>,
    },
}

/// `version` is `Some(n)` when the path was written as `path@vN`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRef {
    pub path: String,
    pub version: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// `first` and `last` are `None` only in a place of one line, as in
    /// `place { after lines 7..7 }`: the version already names that line.
    Lines {
        start: usize,
        end: usize,
        first: Option<String>,
        last: Option<String>,
    },
    Line {
        where_text: String,
    },
    Block {
        kind: BlockKind,
        where_text: String,
    },
    /// The lines from the one line that contains `from` down to the line
    /// above the first line below it that contains `until`.
    Region {
        from: String,
        until: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    Before(Target),
    After(Target),
    BeforeFirstLine,
    AfterLastLine,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    AllLines,
    /// `target { line }` with no `where`: the one line that `find` matches.
    MatchingLine,
    Target(Target),
}

// The canonical layout fixes the program line of each field. These
// helpers give the offsets, so no reader of the tree needs the printer.

/// Program lines of a field with a value of one line: one for the
/// one-line form, three for the block form.
fn field_height(text: &str) -> usize {
    if is_inline(text) { 1 } else { 3 }
}

impl Target {
    /// Program lines that the target takes: its `target` field and the
    /// fields of its locators.
    #[must_use]
    pub fn line_count(&self) -> usize {
        1 + match self {
            Self::Lines { first, last, .. } => {
                first.as_deref().map_or(0, field_height) + last.as_deref().map_or(0, field_height)
            }
            Self::Line { where_text } | Self::Block { where_text, .. } => field_height(where_text),
            Self::Region { from, until } => field_height(from) + field_height(until),
        }
    }

    /// Lines from the head of the target to its `where` field, or `None`
    /// for `lines N..N` and `region`, which have no `where` field.
    #[must_use]
    pub fn where_offset(&self) -> Option<usize> {
        match self {
            Self::Lines { .. } | Self::Region { .. } => None,
            Self::Line { .. } | Self::Block { .. } => Some(1),
        }
    }
}

impl Place {
    /// The target of a place, or `None` for an edge of the file.
    #[must_use]
    pub fn target(&self) -> Option<&Target> {
        match self {
            Self::Before(target) | Self::After(target) => Some(target),
            Self::BeforeFirstLine | Self::AfterLastLine => None,
        }
    }

    /// Program lines that the place takes. The `place` field takes the
    /// position of the `target` field.
    #[must_use]
    pub fn line_count(&self) -> usize {
        self.target().map_or(1, Target::line_count)
    }
}

impl Scope {
    /// Program lines that the scope takes.
    #[must_use]
    pub fn line_count(&self) -> usize {
        match self {
            Self::AllLines | Self::MatchingLine => 1,
            Self::Target(target) => target.line_count(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockKind {
    Indent,
    Brace,
    Bracket,
    Paren,
    Para,
}

impl BlockKind {
    pub(crate) const KEYWORDS: &'static str = "indent, brace, bracket, paren or para";

    pub(crate) fn keyword(self) -> &'static str {
        match self {
            Self::Indent => "indent",
            Self::Brace => "brace",
            Self::Bracket => "bracket",
            Self::Paren => "paren",
            Self::Para => "para",
        }
    }

    pub(crate) fn from_keyword(word: &str) -> Option<Self> {
        match word {
            "indent" => Some(Self::Indent),
            "brace" => Some(Self::Brace),
            "bracket" => Some(Self::Bracket),
            "paren" => Some(Self::Paren),
            "para" => Some(Self::Para),
            _ => None,
        }
    }
}

/// The closing note that a `ParseFailure` adds for a diagnostic that has
/// no help lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Help {
    /// The form of this verb, with the part definitions that it uses.
    Form(&'static str),
    /// The list of verbs, for an error before the verb is known.
    Verbs,
    /// No closing note: the diagnostic is complete.
    None,
}

/// Every error that the parser found, one for each bad statement, in
/// program order. It is never empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseFailure {
    pub errors: Vec<Diagnostic>,
    /// True when a field line has the wrong indentation. The display then
    /// adds a note, so one reply carries both the error and the layout fix.
    pub layout_note: bool,
}

impl fmt::Display for ParseFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut forms: Vec<&str> = Vec::new();
        let mut needs_verbs = false;
        for error in &self.errors {
            if error.has_help_lines() {
                continue;
            }
            match error.form {
                Help::Form(verb) if !forms.contains(&verb) => forms.push(verb),
                Help::Verbs => needs_verbs = true,
                Help::Form(_) | Help::None => {}
            }
        }
        let mut notes = Vec::new();
        if self.layout_note {
            notes.push(
                "note: also write two spaces before each field line, and two more for each level"
                    .to_string(),
            );
        }
        notes.extend(crate::reference::closing_notes(&forms, needs_verbs));
        formatter.write_str(&render_with_notes(&self.errors, &notes))
    }
}

impl std::error::Error for ParseFailure {}
