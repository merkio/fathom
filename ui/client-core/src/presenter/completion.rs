//! Offline completion in the editor (never touches the network): the popup's rules, what
//! accepting does, snippet placeholders, signature help and diagnostics. Views only draw.

use std::ops::Range;

use application::usecases::CompleteSql;
use sql_tools::{
    CompletionRequest, Diagnostic, Engine, Options, SignatureHelp, Suggestion, SuggestionKind,
};

use super::*;

/// Shown with the popup while tables and columns are missing from it.
pub const SCHEMA_LOADING: &str = "Loading the schema...";

/// What the cached answers of a tab were computed from.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Asked {
    text: String,
    cursor: usize,
    generation: u64,
}

/// The stops of an accepted snippet, the last one being where Tab leaves it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Snippet {
    stops: Vec<Range<usize>>,
    current: usize,
    /// The text the stops are offsets into.
    text: String,
    /// The current stop has been typed in; until then the popup stays out of Tab's way.
    typed: bool,
}

impl Snippet {
    /// Follows an edit. False when it was not made inside the current stop.
    fn follow(&mut self, text: &str) -> bool {
        if text == self.text {
            return true;
        }
        let stop = self.stops[self.current].clone();
        let after = self.text.len() - stop.end;
        let inside = text.len() >= stop.start + after
            && text.get(..stop.start) == self.text.get(..stop.start)
            && text.ends_with(&self.text[stop.end..]);
        if !inside {
            return false;
        }
        let end = text.len() - after;
        self.stops[self.current].end = end;
        self.typed = true;
        // Stops further on in the text move with it, whatever their place in the Tab order.
        for (i, other) in self.stops.iter_mut().enumerate() {
            if i != self.current && other.start >= stop.end {
                other.start = other.start + end - stop.end;
                other.end = other.end + end - stop.end;
            }
        }
        text.clone_into(&mut self.text);
        true
    }
}

/// Autocomplete state of one editor tab.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CompletionState {
    /// Highlighted row of the popup.
    pub selected: usize,
    selected_for: Option<Anchor>,
    /// Where the user moved the highlight, which makes Enter accept there.
    navigated: Option<Anchor>,
    /// Where the user pressed Esc; the popup stays closed until the text or cursor changes.
    dismissed: Option<Anchor>,
    /// Where the popup was requested explicitly (Ctrl+Space), so it may show with an empty prefix.
    requested: Option<Anchor>,
    suggestions: Option<(Asked, Vec<Suggestion>)>,
    diagnostics: Option<(Asked, Vec<Diagnostic>)>,
    snippet: Option<Snippet>,
}

impl Presenter {
    /// The engine of the tab's session and the request for `cursor` in its text.
    fn completion_request(&self, id: TabId, cursor: usize) -> Option<(&Engine, CompletionRequest)> {
        let tab = self.tabs.iter().find(|t| t.id == id)?;
        let open = self.open.iter().find(|o| Some(o.session) == tab.session)?;
        let database = (open.dialect.databases == DatabaseModel::Shared)
            .then(|| open.database.clone())
            .flatten();
        let request = CompletionRequest {
            sql: tab.text.clone(),
            cursor,
            options: Options {
                table_aliases: self.prefs.table_aliases,
                snippets: true,
                database,
                known_tables: open.temporary_tables.clone(),
            },
        };
        Some((&open.engine, request))
    }

    fn asked(&self, id: TabId, cursor: usize) -> Option<Asked> {
        let tab = self.tabs.iter().find(|t| t.id == id)?;
        Some(Asked {
            text: tab.text.clone(),
            cursor,
            generation: self.completion_generation,
        })
    }

    /// Local completions for the tab's text at a byte offset. Pure and synchronous, so the
    /// editor can call it on every keystroke. While the schema loads it offers what needs none.
    pub fn suggestions(&self, id: TabId, cursor: usize) -> Vec<Suggestion> {
        self.completion_request(id, cursor)
            .map(|(engine, request)| CompleteSql.execute(engine, &request).suggestions)
            .unwrap_or_default()
    }

    /// The suggestions the popup should show right now (possibly none). The rules: only while
    /// typing a name (or after `.`, or when requested with Ctrl+Space), not after Esc, not
    /// right after a completed word, and `*` is only expanded on request.
    pub fn popup(&mut self, id: TabId, cursor: usize) -> Vec<Suggestion> {
        let Some(asked) = self.asked(id, cursor) else {
            return Vec::new();
        };
        let cached = self
            .tabs
            .iter()
            .find(|t| t.id == id)
            .and_then(|t| t.completion.suggestions.as_ref())
            .filter(|(of, _)| *of == asked)
            .map(|(_, s)| s.clone());
        let mut suggestions = cached.unwrap_or_else(|| self.suggestions(id, cursor));
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return Vec::new();
        };
        tab.completion.suggestions = Some((asked, suggestions.clone()));
        let anchor = (cursor, tab.text.len());
        if tab.completion.selected_for != Some(anchor) {
            tab.completion.selected = 0;
            tab.completion.selected_for = Some(anchor);
        }
        let requested = tab.completion.requested == Some(anchor);
        if !requested {
            suggestions.retain(|s| s.kind != SuggestionKind::Expand);
        }
        let Some(first) = suggestions.first() else {
            return Vec::new();
        };
        let typing = first.range.start < first.range.end
            || tab
                .text
                .get(..cursor)
                .is_some_and(|before| before.ends_with('.'));
        let completed = suggestions.iter().any(|s| {
            s.exact
                && s.kind != SuggestionKind::Snippet
                && tab.text.get(s.range.start..cursor).is_some_and(|typed| {
                    s.text.get(..typed.len()).is_some_and(|head| {
                        head.eq_ignore_ascii_case(typed)
                            && matches!(
                                s.text[typed.len()..].chars().next(),
                                None | Some(' ' | '(')
                            )
                    })
                })
        });
        let untouched = tab
            .completion
            .snippet
            .as_ref()
            .is_some_and(|s| !s.typed && s.text == tab.text);
        let typing = typing && !completed && !untouched;
        if tab.completion.dismissed == Some(anchor) || !(requested || typing) {
            return Vec::new();
        }
        tab.completion.selected = tab.completion.selected.min(suggestions.len() - 1);
        suggestions
    }

    /// A note to show with the popup, or in its place: while the schema loads, wherever a name
    /// is being typed or the popup was asked for.
    pub fn popup_hint(&self, id: TabId, cursor: usize) -> Option<&'static str> {
        let tab = self.tabs.iter().find(|t| t.id == id)?;
        let open = self.open.iter().find(|o| Some(o.session) == tab.session)?;
        let anchor = Some((cursor, tab.text.len()));
        let naming = tab
            .text
            .get(..cursor)
            .and_then(|before| before.chars().next_back())
            .is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '.'));
        let wanted = tab.completion.requested == anchor || naming;
        (matches!(open.schema, Load::Loading) && wanted && tab.completion.dismissed != anchor)
            .then_some(SCHEMA_LOADING)
    }

    /// Whether Enter accepts the highlighted row, or starts a new line as usual. Only after the
    /// user asked: by moving the highlight, or by requesting the popup. Tab always accepts.
    pub fn enter_accepts(&self, id: TabId, cursor: usize) -> bool {
        self.tabs.iter().find(|t| t.id == id).is_some_and(|tab| {
            let anchor = Some((cursor, tab.text.len()));
            tab.completion.requested == anchor || tab.completion.navigated == anchor
        })
    }

    /// Moves the highlighted popup row, wrapping around.
    pub fn move_selection(&mut self, id: TabId, delta: isize, len: usize) {
        if len == 0 {
            return;
        }
        if let Some(tab) = self.tab_mut(id) {
            let current = tab.completion.selected.min(len - 1) as isize;
            tab.completion.selected = (current + delta).rem_euclid(len as isize) as usize;
            tab.completion.navigated = tab.completion.selected_for;
        }
    }

    /// Esc: close the popup until the text or cursor changes.
    pub fn dismiss_popup(&mut self, id: TabId, cursor: usize) {
        if let Some(tab) = self.tab_mut(id) {
            tab.completion.dismissed = Some((cursor, tab.text.len()));
        }
    }

    /// Ctrl+Space: show the popup even though nothing has been typed yet.
    pub fn request_popup(&mut self, id: TabId, cursor: usize) {
        if let Some(tab) = self.tab_mut(id) {
            tab.completion.dismissed = None;
            tab.completion.requested = Some((cursor, tab.text.len()));
        }
    }

    /// Applies a suggestion to the tab's text and returns the new cursor (byte offset). A
    /// suggestion with placeholders selects the first one: see [`Self::placeholder`].
    pub fn accept_suggestion(&mut self, id: TabId, suggestion: &Suggestion) -> Option<usize> {
        let tab = self.tab_mut(id)?;
        let r = suggestion.range.clone();
        let valid = r.start <= r.end
            && r.end <= tab.text.len()
            && tab.text.is_char_boundary(r.start)
            && tab.text.is_char_boundary(r.end);
        if !valid {
            return None;
        }
        tab.text.replace_range(r.clone(), &suggestion.text);
        let outer = tab.completion.snippet.take();
        tab.completion = CompletionState::default();
        let end = r.start + suggestion.text.len();
        if suggestion.placeholders.is_empty() {
            // Accepted while filling in a placeholder.
            tab.completion.snippet = outer.and_then(|mut s| s.follow(&tab.text).then_some(s));
            // The accepted word is complete: no popup for it (after `schema.` there is more).
            if !suggestion.text.ends_with('.') {
                tab.completion.dismissed = Some((end, tab.text.len()));
            }
            return Some(end);
        }
        let mut stops: Vec<Range<usize>> = suggestion
            .placeholders
            .iter()
            .map(|p| r.start + p.start..r.start + p.end)
            .collect();
        stops.push(end..end);
        let cursor = stops[0].end;
        tab.completion.snippet = Some(Snippet {
            stops,
            current: 0,
            text: tab.text.clone(),
            typed: false,
        });
        Some(cursor)
    }

    /// The text to have selected while a snippet is being filled in.
    pub fn placeholder(&self, id: TabId) -> Option<Range<usize>> {
        let tab = self.tabs.iter().find(|t| t.id == id)?;
        let snippet = tab.completion.snippet.as_ref()?;
        snippet.stops.get(snippet.current).cloned()
    }

    /// Every placeholder still to be visited, for drawing.
    pub fn placeholders(&self, id: TabId) -> Vec<Range<usize>> {
        let snippet = self
            .tabs
            .iter()
            .find(|t| t.id == id)
            .and_then(|t| t.completion.snippet.as_ref());
        snippet.map_or_else(Vec::new, |s| s.stops[s.current..s.stops.len() - 1].to_vec())
    }

    /// Tab (or Shift+Tab) inside a snippet: the range to select next. `None` outside one.
    pub fn next_placeholder(&mut self, id: TabId, backwards: bool) -> Option<Range<usize>> {
        let tab = self.tab_mut(id)?;
        let snippet = tab.completion.snippet.as_mut()?;
        if !snippet.follow(&tab.text) {
            tab.completion.snippet = None;
            return None;
        }
        snippet.current = if backwards {
            snippet.current.saturating_sub(1)
        } else {
            snippet.current + 1
        };
        snippet.typed = false;
        let stop = snippet.stops.get(snippet.current).cloned();
        // The last stop only leaves the snippet.
        if snippet.current + 1 >= snippet.stops.len() {
            tab.completion.snippet = None;
        }
        stop
    }

    /// Keeps the placeholders in step with typing; leaving them ends the snippet.
    pub fn sync_placeholders(&mut self, id: TabId, cursor: usize) {
        let Some(tab) = self.tab_mut(id) else {
            return;
        };
        let Some(snippet) = tab.completion.snippet.as_mut() else {
            return;
        };
        let kept = snippet.follow(&tab.text) && {
            let stop = &snippet.stops[snippet.current];
            stop.start <= cursor && cursor <= stop.end
        };
        if !kept {
            tab.completion.snippet = None;
        }
    }

    pub fn cancel_placeholders(&mut self, id: TabId) {
        if let Some(tab) = self.tab_mut(id) {
            tab.completion.snippet = None;
        }
    }

    /// The signature of the call around the cursor, unless dismissed with Esc.
    pub fn signature_help(&self, id: TabId, cursor: usize) -> Option<SignatureHelp> {
        let tab = self.tabs.iter().find(|t| t.id == id)?;
        if tab.completion.dismissed == Some((cursor, tab.text.len())) {
            return None;
        }
        let (engine, request) = self.completion_request(id, cursor)?;
        CompleteSql.signature_help(engine, &request)
    }

    /// Unknown and ambiguous names in the statement at the cursor. Empty when switched off and
    /// whenever the schema is not (or no longer) current.
    pub fn diagnostics(&mut self, id: TabId, cursor: usize) -> Vec<Diagnostic> {
        let ready = self.tabs.iter().find(|t| t.id == id).is_some_and(|tab| {
            self.open
                .iter()
                .any(|o| Some(o.session) == tab.session && matches!(o.schema, Load::Ready(_)))
        });
        if !self.prefs.diagnostics || !ready {
            return Vec::new();
        }
        let Some(asked) = self.asked(id, cursor) else {
            return Vec::new();
        };
        let cached = self
            .tabs
            .iter()
            .find(|t| t.id == id)
            .and_then(|t| t.completion.diagnostics.as_ref())
            .filter(|(of, _)| *of == asked);
        if let Some((_, found)) = cached {
            return found.clone();
        }
        let found = self
            .completion_request(id, cursor)
            .map(|(engine, request)| CompleteSql.diagnose(engine, &request))
            .unwrap_or_default();
        if let Some(tab) = self.tab_mut(id) {
            tab.completion.diagnostics = Some((asked, found.clone()));
        }
        found
    }

    /// The dialect of the connection a tab belongs to (for highlighting).
    pub fn tab_dialect(&self, id: TabId) -> Dialect {
        self.tabs
            .iter()
            .find(|t| t.id == id)
            .and_then(|t| self.open.iter().find(|o| o.connection == t.connection))
            .map_or(Dialect::ANSI, |o| o.dialect)
    }
}
