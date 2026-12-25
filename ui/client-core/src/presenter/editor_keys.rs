//! The keys the editor takes before the text does: the completion popup first, then snippet
//! placeholders, inline ghost text and signature help.

use std::ops::Range;

use sql_tools::{Suggestion, SuggestionKind};

use super::Presenter;
use crate::bridge::TabId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorKey {
    Up,
    Down,
    Enter,
    Escape,
    Tab,
    BackTab,
}

/// What the view does after a key was taken: the text may have changed, so it reads it again,
/// and selects `select` (an empty range is the cursor) when there is one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorEffect {
    pub select: Option<Range<usize>>,
}

/// The short word in front of a suggestion.
pub fn kind_tag(kind: SuggestionKind) -> &'static str {
    match kind {
        SuggestionKind::Keyword => "kw",
        SuggestionKind::Function => "fn",
        SuggestionKind::Schema => "sch",
        SuggestionKind::Table => "tbl",
        SuggestionKind::View => "view",
        SuggestionKind::Column => "col",
        SuggestionKind::Join => "join",
        SuggestionKind::Inline => "ai",
        SuggestionKind::Cte => "cte",
        SuggestionKind::Alias => "name",
        SuggestionKind::Snippet => "snip",
        SuggestionKind::Expand => "*",
        SuggestionKind::Type => "type",
        SuggestionKind::Name => "word",
    }
}

impl Presenter {
    /// Accepts a suggestion and returns what to select: its first placeholder, or the cursor
    /// after it.
    pub fn accept_completion(
        &mut self,
        tab: TabId,
        suggestion: &Suggestion,
    ) -> Option<Range<usize>> {
        let cursor = self.accept_suggestion(tab, suggestion)?;
        let stop = (!suggestion.placeholders.is_empty())
            .then(|| self.placeholder(tab))
            .flatten();
        Some(stop.unwrap_or(cursor..cursor))
    }

    /// A key pressed in the editor. `None`: the editor treats it as usual.
    pub fn editor_key(
        &mut self,
        tab: TabId,
        cursor: usize,
        key: EditorKey,
    ) -> Option<EditorEffect> {
        let done = Some(EditorEffect { select: None });
        let select = |range: Range<usize>| {
            Some(EditorEffect {
                select: Some(range),
            })
        };
        let shown = self.popup(tab, cursor);
        if !shown.is_empty() {
            let n = shown.len();
            match key {
                EditorKey::Down => self.move_selection(tab, 1, n),
                EditorKey::Up => self.move_selection(tab, -1, n),
                EditorKey::Escape => self.dismiss_popup(tab, cursor),
                // Enter is a new line unless the user asked for a suggestion.
                EditorKey::Enter if !self.enter_accepts(tab, cursor) => return None,
                EditorKey::Enter | EditorKey::Tab => {
                    let chosen = self
                        .tabs
                        .iter()
                        .find(|t| t.id == tab)
                        .map_or(0, |t| t.completion.selected)
                        .min(n - 1);
                    let range = self.accept_completion(tab, &shown[chosen])?;
                    return select(range);
                }
                EditorKey::BackTab => return None,
            }
            return done;
        }
        if self.placeholder(tab).is_some() {
            return match key {
                EditorKey::Tab => self.next_placeholder(tab, false).and_then(select),
                EditorKey::BackTab => self.next_placeholder(tab, true).and_then(select),
                EditorKey::Escape => {
                    self.cancel_placeholders(tab);
                    done
                }
                _ => None,
            };
        }
        match key {
            // LLM ghost text: Tab inserts it. Local completions take priority (above).
            EditorKey::Tab if self.inline_ghost(tab, cursor).is_some() => self
                .inline_accept(tab, cursor)
                .and_then(|end| select(end..end)),
            EditorKey::Escape if self.signature_help(tab, cursor).is_some() => {
                self.dismiss_popup(tab, cursor);
                done
            }
            _ => None,
        }
    }
}
