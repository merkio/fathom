//! SQL colouring for the editor, from `sql-tools`' own lexer (the same as the other front
//! ends), through the editor's highlighter hook.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

use domain::Dialect;
use gpui_kit::base::input::{FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter, Rope};
use gpui_kit::component::input::EditorState;
use gpui_kit::{Context, HighlightStyle, Hsla, SharedString, Window};
use sql_tools::{SyntaxClass, highlight};

use crate::theme::Palette;

/// What the colouring depends on besides the text; the editor view keeps it current.
#[derive(Clone)]
pub(crate) struct Colouring {
    pub dialect: Rc<Cell<Dialect>>,
    pub palette: Rc<Cell<Palette>>,
}

pub(crate) struct SqlHighlighter {
    colouring: Colouring,
    spans: Vec<(Range<usize>, SyntaxClass)>,
}

impl SqlHighlighter {
    pub fn new(colouring: Colouring) -> Self {
        Self {
            colouring,
            spans: Vec::new(),
        }
    }

    fn lex(&mut self, text: &str) {
        self.spans = highlight(text, &self.colouring.dialect.get())
            .into_iter()
            .map(|s| (s.range, s.class))
            .collect();
    }
}

fn colour(class: SyntaxClass, p: &Palette) -> Option<Hsla> {
    match class {
        SyntaxClass::Keyword => Some(p.sql_keyword),
        SyntaxClass::Function => Some(p.sql_function),
        SyntaxClass::String => Some(p.sql_string),
        SyntaxClass::Number => Some(p.sql_number),
        SyntaxClass::Comment => Some(p.sql_comment),
        SyntaxClass::Identifier | SyntaxClass::Punctuation | SyntaxClass::Whitespace => None,
    }
}

/// Runs that cover `range` exactly, in order, as the editor asks for them.
fn runs(
    spans: &[(Range<usize>, SyntaxClass)],
    range: &Range<usize>,
    p: &Palette,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut out = Vec::new();
    let mut at = range.start;
    let first = spans.partition_point(|(r, _)| r.end <= range.start);
    for (span, class) in &spans[first..] {
        if span.start >= range.end {
            break;
        }
        let start = span.start.max(at);
        let end = span.end.min(range.end);
        if end <= start {
            continue;
        }
        if start > at {
            out.push((at..start, HighlightStyle::default()));
        }
        let style = HighlightStyle {
            color: colour(*class, p),
            ..HighlightStyle::default()
        };
        out.push((start..end, style));
        at = end;
    }
    if at < range.end {
        out.push((at..range.end, HighlightStyle::default()));
    }
    out
}

impl InputHighlighter for SqlHighlighter {
    fn language(&self) -> SharedString {
        "sql".into()
    }

    fn update(
        &mut self,
        _: Option<InputEdit>,
        text: &Rope,
        _: bool,
        _: &mut Window,
        _: &mut Context<EditorState>,
    ) {
        self.lex(&text.to_string());
    }

    fn styles(
        &self,
        range: &Range<usize>,
        _: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        runs(&self.spans, range, &self.colouring.palette.get())
    }

    fn fold_ranges(&self, _: &Rope) -> Vec<FoldRange> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_runs_cover_any_range_exactly() {
        let text = "select 'é' -- x\nfrom t";
        let mut h = SqlHighlighter::new(Colouring {
            dialect: Rc::new(Cell::new(Dialect::ANSI)),
            palette: Rc::new(Cell::new(Palette::light())),
        });
        h.lex(text);
        let p = Palette::light();
        for start in 0..=text.len() {
            for end in start..=text.len() {
                let found = runs(&h.spans, &(start..end), &p);
                let mut at = start;
                for (r, _) in &found {
                    assert_eq!(r.start, at);
                    assert!(r.end > r.start);
                    at = r.end;
                }
                assert_eq!(at, end);
            }
        }
        let keyword = runs(&h.spans, &(0..6), &p);
        assert_eq!(keyword[0].1.color, Some(p.sql_keyword));
    }
}
