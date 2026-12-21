//! The search box of the watch screen: the matcher and the highlight of a hit.

use super::{Color, Modifier, Regex, RegexBuilder, Span, Style};

pub(super) enum SearchMatcher {
    Regex(Regex),
    Literal(String),
}

impl SearchMatcher {
    pub(super) fn is_match(&self, text: &str) -> bool {
        match self {
            Self::Regex(re) => re.is_match(text),
            Self::Literal(needle) => text.to_lowercase().contains(needle),
        }
    }

    fn find_ranges(&self, text: &str) -> Vec<std::ops::Range<usize>> {
        match self {
            Self::Regex(re) => {
                let mut ranges = Vec::new();
                for hit in re.find_iter(text) {
                    if hit.start() < hit.end() {
                        ranges.push(hit.start()..hit.end());
                    }
                }
                ranges
            }
            Self::Literal(_) => Vec::new(),
        }
    }
}

pub(super) fn compile_search(query: &str) -> Option<SearchMatcher> {
    if query.is_empty() {
        return None;
    }
    if let Ok(re) = RegexBuilder::new(query)
        .case_insensitive(true)
        .multi_line(true)
        .build()
    {
        return Some(SearchMatcher::Regex(re));
    }
    if let Ok(re) = RegexBuilder::new(&regex::escape(query))
        .multi_line(true)
        .case_insensitive(true)
        .build()
    {
        return Some(SearchMatcher::Regex(re));
    }
    Some(SearchMatcher::Literal(query.to_lowercase()))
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
    matcher: Option<&SearchMatcher>,
) -> Vec<Span<'static>> {
    let Some(pat) = matcher else {
        return vec![Span::styled(text.to_string(), base_style)];
    };
    let ranges = pat.find_ranges(text);
    if ranges.is_empty() {
        return vec![Span::styled(text.to_string(), base_style)];
    }
    let highlight = search_match_style();
    let mut spans = Vec::with_capacity(ranges.len() * 2 + 1);
    let mut cursor = 0;
    for range in ranges {
        if range.start > cursor {
            spans.push(Span::styled(
                text[cursor..range.start].to_string(),
                base_style,
            ));
        }
        spans.push(Span::styled(
            text[range.start..range.end].to_string(),
            highlight,
        ));
        cursor = range.end;
    }
    if cursor < text.len() {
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
