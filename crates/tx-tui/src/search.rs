//! The search box of the watch screen: the matcher and the highlight of a hit.

use super::{Color, Modifier, Regex, RegexBuilder, Span, Style};

/// The regex of the search box. A query that is not a regex is plain text.
pub(super) fn compile_search(query: &str) -> Option<Regex> {
    if query.is_empty() {
        return None;
    }
    let build = |pattern: &str| {
        RegexBuilder::new(pattern)
            .case_insensitive(true)
            .multi_line(true)
            .build()
    };
    build(query).or_else(|_| build(&regex::escape(query))).ok()
}

pub(super) fn search_match_style() -> Style {
    Style::default()
        .fg(Color::Black)
        .bg(Color::Yellow)
        .add_modifier(Modifier::BOLD)
}

pub(super) fn highlight_spans(
    text: &str,
    base_style: Style,
    matcher: Option<&Regex>,
) -> Vec<Span<'static>> {
    let Some(matcher) = matcher else {
        return vec![Span::styled(text.to_string(), base_style)];
    };
    let highlight = search_match_style();
    let mut spans = Vec::new();
    let mut cursor = 0;
    for hit in matcher.find_iter(text).filter(|hit| !hit.is_empty()) {
        if hit.start() > cursor {
            spans.push(Span::styled(
                text[cursor..hit.start()].to_string(),
                base_style,
            ));
        }
        spans.push(Span::styled(hit.as_str().to_string(), highlight));
        cursor = hit.end();
    }
    if cursor < text.len() || spans.is_empty() {
        spans.push(Span::styled(text[cursor..].to_string(), base_style));
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlight_spans_marks_regex_and_literal_matches() {
        let base = Style::default().fg(Color::Green);
        let matcher = compile_search("foo|bar").expect("regex compiles");
        let spans = highlight_spans("+fn foo_and_BAR()", base, Some(&matcher));
        let texts: Vec<&str> = spans.iter().map(|span| span.content.as_ref()).collect();
        assert_eq!(texts, vec!["+fn ", "foo", "_and_", "BAR", "()"]);
        assert_eq!(spans[0].style, base);
        assert_eq!(spans[1].style, search_match_style());
        assert_eq!(spans[2].style, base);
        assert_eq!(spans[3].style, search_match_style());
        assert_eq!(spans[4].style, base);

        let literal_matcher = compile_search("foo(").expect("escaped literal compiles");
        let literal_spans = highlight_spans("+fn FOO(x)", base, Some(&literal_matcher));
        let literal_texts: Vec<&str> = literal_spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        assert_eq!(literal_texts, vec!["+fn ", "FOO(", "x)"]);
        assert_eq!(literal_spans[1].style, search_match_style());
    }

    #[test]
    fn highlight_spans_leaves_unmatched_text_unchanged() {
        let base = Style::default().fg(Color::Red);
        let matcher = compile_search("missing").expect("regex compiles");
        let no_hit = highlight_spans("-let value = 1;", base, Some(&matcher));
        assert_eq!(no_hit.len(), 1);
        assert_eq!(no_hit[0].content.as_ref(), "-let value = 1;");
        assert_eq!(no_hit[0].style, base);

        let no_matcher = highlight_spans("-let value = 1;", base, None);
        assert_eq!(no_matcher.len(), 1);
        assert_eq!(no_matcher[0].style, base);
    }
}
