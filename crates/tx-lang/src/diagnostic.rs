//! The diagnostic of a rejected program, in the shape of a compiler
//! diagnostic, and the one renderer for it.

use std::fmt;

use crate::ast::Help;

/// A `note:` or a `help:` of a diagnostic. `lines` print raw from column
/// 0, so an agent can copy a suggested program line byte for byte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub text: String,
    pub lines: Vec<String>,
}

/// One error of a program, bound to one line of the program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// The 1-based line of the program.
    pub line: usize,
    pub headline: String,
    /// Character offset and character length of the carets in the line.
    /// `None` marks the line without its leading and trailing whitespace.
    pub span: Option<(usize, usize)>,
    pub label: Option<String>,
    pub notes: Vec<Note>,
    pub help: Option<Note>,
    /// The closing note that a parse failure adds, when `help` has no lines.
    /// `Help::None` is the default: a diagnostic is complete by itself.
    pub form: Help,
    /// The text of the program line. `with_source` sets it.
    pub snippet: Option<String>,
    /// Text that `with_source` searches in the line to set a missing span.
    mark: Option<String>,
}

impl Diagnostic {
    #[must_use]
    pub fn new(line: usize, headline: impl Into<String>) -> Self {
        Self {
            line,
            headline: headline.into(),
            span: None,
            label: None,
            notes: Vec::new(),
            help: None,
            form: Help::None,
            snippet: None,
            mark: None,
        }
    }

    #[must_use]
    pub fn span(mut self, start: usize, len: usize) -> Self {
        self.span = Some((start, len));
        self
    }

    #[must_use]
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    #[must_use]
    pub fn note(mut self, text: impl Into<String>) -> Self {
        self.notes.push(Note {
            text: text.into(),
            lines: Vec::new(),
        });
        self
    }

    /// Add raw lines to the last note. Without a note, nothing changes.
    #[must_use]
    pub fn note_lines<I, T>(mut self, lines: I) -> Self
    where
        I: IntoIterator<Item = T>,
        T: Into<String>,
    {
        if let Some(note) = self.notes.last_mut() {
            note.lines.extend(lines.into_iter().map(Into::into));
        }
        self
    }

    #[must_use]
    pub fn help(mut self, text: impl Into<String>) -> Self {
        self.help = Some(Note {
            text: text.into(),
            lines: Vec::new(),
        });
        self
    }

    /// Add raw lines to the help. Without a help text, the text is empty.
    #[must_use]
    pub fn help_lines<I, T>(mut self, lines: I) -> Self
    where
        I: IntoIterator<Item = T>,
        T: Into<String>,
    {
        let help = self.help.get_or_insert_with(|| Note {
            text: String::new(),
            lines: Vec::new(),
        });
        help.lines.extend(lines.into_iter().map(Into::into));
        self
    }

    #[must_use]
    pub fn with_form(mut self, form: Help) -> Self {
        self.form = form;
        self
    }

    pub(crate) fn at(mut self, text: impl Into<String>) -> Self {
        self.mark = Some(text.into());
        self
    }

    /// Indent the lines of the notes and of the help by one margin. A fix
    /// for a field inside a "to" field needs the indent of that field.
    #[must_use]
    pub(crate) fn deepen(mut self, width: usize) -> Self {
        let margin = " ".repeat(width);
        let notes = self.notes.iter_mut().chain(self.help.as_mut());
        for note in notes {
            for line in &mut note.lines {
                line.insert_str(0, &margin);
            }
        }
        self
    }

    /// Set the snippet from the program text. A line that the program
    /// does not have leaves no snippet.
    #[must_use]
    pub fn with_source(mut self, source: &str) -> Self {
        let mut lines: Vec<&str> = source.split('\n').collect();
        if lines.last() == Some(&"") {
            lines.pop();
        }
        let text = self.line.checked_sub(1).and_then(|index| lines.get(index));
        self.snippet = text.map(|text| (*text).to_string());
        if let (None, Some(mark), Some(text)) = (self.span, &self.mark, text)
            && let Some(byte) = text.find(mark.as_str())
        {
            self.span = Some((text[..byte].chars().count(), mark.chars().count()));
        }
        self
    }

    pub(crate) fn has_help_lines(&self) -> bool {
        self.help
            .as_ref()
            .is_some_and(|help| !help.lines.is_empty())
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&render_diagnostic(self))
    }
}

/// The full reply for a rejected program: each diagnostic, then the
/// summary line. The text has no final line end.
#[must_use]
pub fn render_rejection(diagnostics: &[Diagnostic]) -> String {
    render_with_notes(diagnostics, &[])
}

/// Like `render_rejection`, with closing notes before the summary. Each
/// closing note is a complete `note:` block.
pub(crate) fn render_with_notes(diagnostics: &[Diagnostic], closing: &[String]) -> String {
    let mut parts: Vec<String> = Vec::new();
    for diagnostic in diagnostics {
        parts.push(render_diagnostic(diagnostic));
    }
    parts.extend(closing.iter().cloned());
    let count = diagnostics.len();
    let noun = if count == 1 { "error" } else { "errors" };
    parts.push(format!(
        "error: program rejected with {count} {noun}; nothing staged"
    ));
    parts.join("\n\n")
}

/// Longest program line that a reply echoes, in characters.
const LINE_CAP: usize = 200;

/// Cut a long line at `LINE_CAP` characters and mark the cut. The cut
/// falls on a character boundary, so no character splits.
pub(crate) fn clip_line(text: &str) -> String {
    let Some((cut, _)) = text.char_indices().nth(LINE_CAP) else {
        return text.to_string();
    };
    format!("{}...", &text[..cut])
}

fn render_diagnostic(diagnostic: &Diagnostic) -> String {
    let number = diagnostic.line.to_string();
    let pad = " ".repeat(number.len());
    let mut rows = vec![
        format!("error: {}", diagnostic.headline),
        format!("{pad}--> program:{number}"),
    ];
    if let Some(source) = &diagnostic.snippet {
        rows.push(format!("{pad} |"));
        let shown = source.replace('\r', "\u{240d}");
        rows.push(
            format!("{number} | {}", clip_line(shown.trim_end()))
                .trim_end()
                .to_string(),
        );
        let mut caret_row = format!("{pad} | {}", carets(diagnostic, source));
        if let Some(label) = &diagnostic.label {
            caret_row.push(' ');
            caret_row.push_str(label);
        }
        rows.push(caret_row);
    }
    for note in &diagnostic.notes {
        push_note(&mut rows, "note", note);
    }
    if let Some(help) = &diagnostic.help {
        push_note(&mut rows, "help", help);
    }
    rows.join("\n")
}

fn push_note(rows: &mut Vec<String>, kind: &str, note: &Note) {
    rows.push(format!("{kind}: {}", note.text).trim_end().to_string());
    rows.extend(note.lines.iter().cloned());
}

/// Spaces and tabs up to the span, then one caret for each spanned
/// character. A tab stays a tab, so the carets align in any tab width.
fn carets(diagnostic: &Diagnostic, source: &str) -> String {
    let lead = source.chars().take_while(|ch| ch.is_whitespace()).count();
    let (start, len) = if let Some(span) = diagnostic.span {
        span
    } else {
        (lead, source.trim().chars().count())
    };
    let mut text = String::new();
    let mut chars = source.chars();
    for _ in 0..start.min(LINE_CAP) {
        text.push(if chars.next() == Some('\t') {
            '\t'
        } else {
            ' '
        });
    }
    for _ in 0..len.min(LINE_CAP.saturating_sub(start)).max(1) {
        text.push('^');
    }
    text
}
