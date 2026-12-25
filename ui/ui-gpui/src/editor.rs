//! The SQL editor: the library's code editor with highlighting from `sql-tools`, and drawn over
//! it the completion popup, signature help, snippet stops and underlines, all as the presenter
//! says.

use std::cell::Cell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use client_core::TabId;
use application::llm::StatementKind;
use client_core::presenter::{EditorEffect, EditorKey, Presenter, kind_tag};
use gpui_kit::base::input::{TextDecoration, TextDecorationCollection};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{
    Editor, EditorState, Enter, Escape, IndentInline, InputEvent, MoveDown, MoveUp, OutdentInline,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    Action, Anchor, App, Context, Entity, Focusable as _, HighlightStyle, IntoElement,
    MouseMoveEvent, Pixels, Point, Render, Role, ScrollStrategy, StatefulInteractiveElement,
    StyledText, Subscription, Task, TestSupportExt as _, TextRun, UnderlineStyle, UniformListScrollHandle,
    Window,
    anchored, deferred, div, point, px, uniform_list,
};
use sql_tools::{Diagnostic, SignatureHelp, Suggestion};

use crate::highlight::{Colouring, SqlHighlighter};
use crate::model::{Changed, Model};
use crate::theme::{self, Palette, palette};
use crate::widgets::muted;

const POPUP_MIN_WIDTH: f32 = 240.;
const POPUP_MAX_WIDTH: f32 = 520.;
/// Rows measured for the popup's width: more are seldom near the top.
const POPUP_SCANNED: usize = 60;
const ROW_HEIGHT: f32 = 24.;
const POPUP_ROWS: usize = 9;

/// One tab's editor, kept while the tab lives so that its undo history and cursor do.
struct Slot {
    state: Entity<EditorState>,
    colouring: Colouring,
    /// The underlines in the editor and the text they were set for.
    marks: (String, Vec<Diagnostic>),
    stops: Vec<Range<usize>>,
    decorations: TextDecorationCollection,
    underlines: TextDecorationCollection,
    cursor: usize,
    _subscriptions: [Subscription; 2],
}

/// An inline suggestion where it will be drawn.
struct GhostText {
    text: String,
    /// The statement it would complete is not a plain read.
    warn: bool,
    /// Where the text of the cursor's line starts, for the lines after the first.
    left: Pixels,
}

pub(crate) struct EditorPane {
    model: Entity<Model>,
    slots: HashMap<TabId, Slot>,
    popup_scroll: UniformListScrollHandle,
    /// The underlined name the pointer is over.
    hovered: Option<usize>,
    /// Wakes the pane when an inline suggestion is due to be asked for.
    due: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

/// What is drawn over the editor this frame.
struct Over {
    popup: Vec<Suggestion>,
    selected: usize,
    hint: Option<&'static str>,
    help: Option<SignatureHelp>,
    caret: Point<Pixels>,
    line_height: Pixels,
}

impl EditorPane {
    pub fn new(model: Entity<Model>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions =
            vec![
                cx.subscribe_in(&model, window, |this, _, _: &Changed, window, cx| {
                    this.sync(window, cx)
                }),
            ];
        let mut this = Self {
            model,
            slots: HashMap::new(),
            popup_scroll: UniformListScrollHandle::new(),
            hovered: None,
            due: None,
            _subscriptions: subscriptions,
        };
        this.sync(window, cx);
        this
    }

    fn selected(&self, cx: &App) -> Option<TabId> {
        self.model.read(cx).presenter().selected
    }

    pub fn state(&self, cx: &App) -> Option<(TabId, Entity<EditorState>)> {
        let tab = self.selected(cx)?;
        Some((tab, self.slots.get(&tab)?.state.clone()))
    }

    /// Whether the keyboard is in the editor.
    pub fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.state(cx)
            .is_some_and(|(_, s)| s.focus_handle(cx).is_focused(window))
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((_, state)) = self.state(cx) {
            state.update(cx, |s, cx| s.focus(window, cx));
        }
    }

    /// The "show completions" shortcut.
    pub fn request_popup(&mut self, cx: &mut Context<Self>) {
        let Some((tab, state)) = self.state(cx) else {
            return;
        };
        let cursor = state.read(cx).cursor();
        self.model
            .update(cx, |m, cx| m.edit(cx, |p| p.request_popup(tab, cursor)));
    }

    fn create(&mut self, tab: TabId, window: &mut Window, cx: &mut Context<Self>) {
        let presenter = self.model.read(cx).presenter();
        let text = presenter
            .tabs
            .iter()
            .find(|t| t.id == tab)
            .map(|t| t.text.clone())
            .unwrap_or_default();
        let colouring = Colouring {
            dialect: Rc::new(Cell::new(presenter.tab_dialect(tab))),
            palette: Rc::new(Cell::new(palette(cx))),
        };
        let factory = colouring.clone();
        let state = cx.new(|cx| {
            let mut state = EditorState::new(window, cx)
                .placeholder("SELECT ...")
                .line_number(true)
                .folding(false)
                .indent_guides(false)
                .default_value(text);
            state.set_highlighter_factory(
                Rc::new(move |_| Some(Box::new(SqlHighlighter::new(factory.clone())))),
                cx,
            );
            state.set_highlighter("sql", cx);
            state
        });
        let [decorations, underlines] = [(); 2]
            .map(|()| state.update(cx, |s, cx| s.create_decorations_collection(Vec::new(), cx)));
        let subscriptions = [
            cx.subscribe_in(
                &state,
                window,
                move |this, state, event: &InputEvent, _, cx| {
                    match event {
                        InputEvent::Change => this.typed(tab, state, cx),
                        // Losing the keyboard stops a suggestion that was on its way.
                        InputEvent::Focus | InputEvent::Blur => cx.notify(),
                        InputEvent::PressEnter { .. } => {}
                    }
                },
            ),
            cx.observe_in(&state, window, move |this, state, window, cx| {
                this.moved(tab, &state, window, cx);
            }),
        ];
        self.slots.insert(
            tab,
            Slot {
                state,
                colouring,
                marks: Default::default(),
                stops: Vec::new(),
                decorations,
                underlines,
                cursor: 0,
                _subscriptions: subscriptions,
            },
        );
    }

    /// The text changed under the keyboard.
    fn typed(&mut self, tab: TabId, state: &Entity<EditorState>, cx: &mut Context<Self>) {
        let (text, cursor) = {
            let s = state.read(cx);
            (s.value().to_string(), s.cursor())
        };
        if let Some(slot) = self.slots.get_mut(&tab) {
            slot.cursor = cursor;
        }
        self.model.update(cx, |m, cx| {
            m.edit(cx, |p| {
                if let Some(t) = p.tab_mut(tab) {
                    t.text = text;
                }
                p.note_cursor(tab, cursor);
                p.sync_placeholders(tab, cursor);
            });
        });
    }

    /// Something about the editor changed, perhaps only the cursor.
    fn moved(
        &mut self,
        tab: TabId,
        state: &Entity<EditorState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (cursor, unchanged) = {
            let s = state.read(cx);
            let text = self
                .model
                .read(cx)
                .presenter()
                .tabs
                .iter()
                .find(|t| t.id == tab)
                .map(|t| t.text.as_str());
            (s.cursor(), text == Some(s.value().as_str()))
        };
        let moved = self.slots.get(&tab).is_some_and(|s| s.cursor != cursor);
        // Typing is handled by `typed`, which follows.
        if moved && unchanged {
            if let Some(slot) = self.slots.get_mut(&tab) {
                slot.cursor = cursor;
            }
            self.model.update(cx, |m, cx| {
                m.edit(cx, |p| {
                    p.note_cursor(tab, cursor);
                    p.sync_placeholders(tab, cursor);
                });
            });
        }
        cx.notify();
        // The popup is placed at the caret, which is known once the editor has been laid out.
        cx.on_next_frame(window, |_, _, cx| cx.notify());
    }

    /// Brings the selected tab's editor in line with the presenter.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let presenter = self.model.read(cx).presenter();
        let live: Vec<TabId> = presenter.tabs.iter().map(|t| t.id).collect();
        self.slots.retain(|id, _| live.contains(id));
        let Some(tab) = presenter.selected else {
            cx.notify();
            return;
        };
        if !self.slots.contains_key(&tab) {
            self.create(tab, window, cx);
        }
        let now = palette(cx);
        let presenter = self.model.read(cx).presenter();
        let Some(t) = presenter.tabs.iter().find(|t| t.id == tab) else {
            return;
        };
        let (text, dialect) = (t.text.clone(), presenter.tab_dialect(tab));
        let stops = presenter.placeholders(tab);
        let Some(slot) = self.slots.get_mut(&tab) else {
            return;
        };
        let state = slot.state.clone();
        if state.read(cx).value().as_str() != text {
            // Put there by history, a saved query, a table or a completion.
            state.update(cx, |s, cx| replace(s, &text, window, cx));
        }
        if slot.colouring.dialect.get() != dialect || slot.colouring.palette.get() != now {
            slot.colouring.dialect.set(dialect);
            slot.colouring.palette.set(now);
            // Lexes and draws the text again.
            state.update(cx, |s, cx| s.set_highlighter("sql", cx));
        }
        if slot.stops != stops {
            slot.stops.clone_from(&stops);
            let style = HighlightStyle {
                background_color: Some(now.accent_soft),
                ..HighlightStyle::default()
            };
            let decorations = stops
                .iter()
                .map(|r| TextDecoration::new(r.clone(), style))
                .collect();
            slot.decorations.set(decorations, cx);
        }
        self.underline(tab, cx);
        cx.notify();
    }

    fn underline(&mut self, tab: TabId, cx: &mut Context<Self>) {
        let Some(slot) = self.slots.get(&tab) else {
            return;
        };
        let (state, cursor) = (slot.state.clone(), slot.cursor);
        let marks = self
            .model
            .update(cx, |m, _| m.cached().diagnostics(tab, cursor));
        let text = state.read(cx).value().to_string();
        let Some(slot) = self.slots.get_mut(&tab) else {
            return;
        };
        if slot.marks.0 == text && slot.marks.1 == marks {
            return;
        }
        slot.marks = (text, marks.clone());
        // An explanation left open would be about the text before.
        self.hovered = None;
        let style = HighlightStyle {
            underline: Some(UnderlineStyle {
                thickness: px(1.),
                color: Some(palette(cx).danger),
                wavy: true,
            }),
            ..HighlightStyle::default()
        };
        let underlines = marks
            .iter()
            .map(|m| TextDecoration::new(m.range.clone(), style))
            .collect();
        slot.underlines.set(underlines, cx);
    }

    /// Finds the underlined name under the pointer.
    fn point(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let hovered = self.state(cx).and_then(|(tab, state)| {
            let marks = &self.slots.get(&tab)?.marks.1;
            let state = state.read(cx);
            marks.iter().position(|m| {
                state
                    .range_to_bounds(&m.range)
                    .is_some_and(|b| b.contains(&at))
            })
        });
        if hovered != self.hovered {
            self.hovered = hovered;
            cx.notify();
        }
    }

    /// What is wrong with the name the pointer is over.
    fn explanation(&self, tab: TabId, cx: &App) -> Option<impl IntoElement + use<>> {
        let slot = self.slots.get(&tab)?;
        let mark = slot.marks.1.get(self.hovered?)?;
        let bounds = slot.state.read(cx).range_to_bounds(&mark.range)?;
        let p = palette(cx);
        let text = explained(mark);
        Some(deferred(
            anchored()
                .position(point(bounds.left(), bounds.bottom() + px(2.)))
                .snap_to_window()
                .child(
                    div()
                        .id("diagnostic")
                        .role(Role::Tooltip)
                        .aria_label(text.clone())
                        .max_w(px(420.))
                        .px_2()
                        .py_1()
                        .bg(p.bg)
                        .border_1()
                        .border_color(p.danger)
                        .rounded(px(6.))
                        .shadow_md()
                        .text_size(px(12.))
                        .font_family(cx.theme().font_family.clone())
                        .children(text.split('\n').map(|line| div().child(line.to_owned())))
                        .test_support(),
                ),
        ))
    }

    /// Says to assistive technology what is underlined, which colour alone does not.
    fn problems(&self, tab: TabId) -> Option<impl IntoElement + use<>> {
        let marks = &self.slots.get(&tab)?.marks.1;
        (!marks.is_empty()).then(|| {
            let found: Vec<String> = marks.iter().map(explained).collect();
            div()
                .id("problems")
                .role(Role::Status)
                .aria_label(found.join("; ").replace('\n', " "))
                .absolute()
                .size_0()
                .test_support()
        })
    }

    /// Offers a key to the presenter. When it takes it, the editor does not see it.
    fn key(&mut self, key: EditorKey, window: &mut Window, cx: &mut Context<Self>) {
        let Some((tab, state)) = self.state(cx) else {
            return;
        };
        let (cursor, composing) = {
            let s = state.read(cx);
            (s.cursor(), s.is_composing())
        };
        // While an input method composes, every key is its own.
        if composing {
            return;
        }
        let effect = self.model.update(cx, |m, cx| {
            let taken = m.cached().editor_key(tab, cursor, key);
            if taken.is_some() {
                m.edit(cx, |_| {});
            }
            taken
        });
        if let Some(effect) = effect {
            cx.stop_propagation();
            self.apply(tab, effect, window, cx);
        }
    }

    fn apply(
        &mut self,
        tab: TabId,
        effect: EditorEffect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync(window, cx);
        if let Some((range, slot)) = effect.select.zip(self.slots.get_mut(&tab)) {
            slot.cursor = range.end;
            let state = slot.state.clone();
            state.update(cx, |s, cx| {
                s.set_selected_range(range.clone(), cx);
                s.focus(window, cx);
            });
            self.model
                .update(cx, |m, cx| m.edit(cx, |p| p.note_cursor(tab, range.end)));
        }
        self.popup_scroll.scroll_to_item(
            self.model
                .read(cx)
                .presenter()
                .tabs
                .iter()
                .find(|t| t.id == tab)
                .map_or(0, |t| t.completion.selected),
            ScrollStrategy::Nearest,
        );
        cx.on_next_frame(window, |_, _, cx| cx.notify());
    }

    fn accept(&mut self, suggestion: &Suggestion, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.selected(cx) else { return };
        let range = self.model.update(cx, |m, cx| {
            m.edit(cx, |p| p.accept_completion(tab, suggestion))
        });
        if range.is_some() {
            self.apply(tab, EditorEffect { select: range }, window, cx);
        }
    }

    /// Drives the presenter's debounce of inline suggestions. It decides whether anything is
    /// sent; nothing is while they are off, or while the completion popup is open.
    fn suggest(&mut self, tab: TabId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(slot) = self.slots.get(&tab) else {
            return;
        };
        let state = slot.state.clone();
        let focused = state.focus_handle(cx).is_focused(window);
        let (cursor, composing) = {
            let s = state.read(cx);
            (s.cursor(), s.is_composing())
        };
        let now = cx.background_executor().now();
        let wake = self.model.update(cx, |m, _| {
            m.quietly(|p| {
                let busy = composing || !p.popup(tab, cursor).is_empty();
                p.inline_tick(now, tab, cursor, focused, busy)
            })
        });
        self.due = wake.map(|wait| {
            let timer = cx.background_executor().timer(wait);
            cx.spawn(async move |this, cx| {
                timer.await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
        });
    }

    /// The suggestion made for exactly where the cursor is, and where to draw it.
    fn ghost(&self, tab: TabId, window: &Window, cx: &App) -> Option<GhostText> {
        let state = &self.slots.get(&tab)?.state;
        if !state.focus_handle(cx).is_focused(window) {
            return None;
        }
        let s = state.read(cx);
        let cursor = s.cursor();
        let ghost = self
            .model
            .read(cx)
            .presenter()
            .inline_ghost(tab, cursor)?;
        let text = s.value();
        let line = text.get(..cursor)?.rfind('\n').map_or(0, |at| at + 1);
        let left = s.range_to_bounds(&(line..line))?.left();
        Some(GhostText {
            text: ghost.text.clone(),
            warn: !matches!(ghost.safety, None | Some(StatementKind::Read)),
            left,
        })
    }

    fn over(&mut self, tab: TabId, window: &Window, cx: &mut Context<Self>) -> Option<Over> {
        let state = self.slots.get(&tab)?.state.clone();
        let focused = state.focus_handle(cx).is_focused(window);
        let s = state.read(cx);
        if !focused || s.is_composing() {
            return None;
        }
        let cursor = s.cursor();
        let (bounds, line_height) = s.cursor_layout()?;
        let (popup, selected, hint, help) = self.model.update(cx, |m, _| {
            let p: &mut Presenter = m.cached();
            let popup = p.popup(tab, cursor);
            let selected = p
                .tabs
                .iter()
                .find(|t| t.id == tab)
                .map_or(0, |t| t.completion.selected);
            (
                popup,
                selected,
                p.popup_hint(tab, cursor),
                p.signature_help(tab, cursor),
            )
        });
        Some(Over {
            popup,
            selected,
            hint,
            help,
            caret: bounds.origin,
            line_height,
        })
    }

    fn popup(&self, over: &Over, window: &mut Window, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if over.popup.is_empty() && over.hint.is_none() {
            return None;
        }
        let p = palette(cx);
        let items = Rc::new(over.popup.clone());
        let count = items.len();
        let selected = over.selected;
        let doc = items.get(selected).and_then(|s| s.doc.clone());
        let list_items = items.clone();
        let pane = cx.entity();
        let list = uniform_list("completion-list", count, move |range, _, cx| {
            range
                .map(|ix| {
                    let item = list_items[ix].clone();
                    let pane = pane.clone();
                    suggestion_row(ix, &item, ix == selected, &palette(cx)).on_click(
                        move |_, window, cx| {
                            pane.update(cx, |this, cx| this.accept(&item, window, cx));
                        },
                    )
                })
                .collect()
        })
        .track_scroll(&self.popup_scroll)
        .h(px(count.min(POPUP_ROWS) as f32 * ROW_HEIGHT));
        let width = popup_width(&items, window);
        let below = point(over.caret.x, over.caret.y + over.line_height + px(2.));
        Some(deferred(
            anchored().position(below).snap_to_window().child(
                div()
                    .id("completion")
                    .role(Role::ListBox)
                    .aria_label("Completions")
                    .test_support()
                    .occlude()
                    .w(width)
                    .bg(p.bg)
                    .border_1()
                    .border_color(p.border_strong)
                    .rounded(px(8.))
                    .shadow_lg()
                    .p_1()
                    .when(count > 0, |d| d.child(list))
                    .when_some(doc, |d, doc| {
                        d.child(
                            div()
                                .px_2()
                                .py_1()
                                .border_t_1()
                                .border_color(p.border)
                                .text_size(px(12.))
                                .text_color(p.text_muted)
                                .child(doc),
                        )
                    })
                    .when_some(over.hint, |d, hint| {
                        d.child(
                            div()
                                .id("completion-hint")
                                .role(Role::Status)
                                .aria_label(hint)
                                .test_support()
                                .px_2()
                                .py_1()
                                .child(muted(hint, cx)),
                        )
                    }),
            ),
        ))
    }

    /// The suggestion, muted, after the cursor. It is not part of the text until accepted.
    fn ghost_text(
        &self,
        ghost: &GhostText,
        over: &Over,
        cx: &App,
    ) -> Option<impl IntoElement + use<>> {
        if !over.popup.is_empty() {
            return None;
        }
        let p = palette(cx);
        let color = if ghost.warn { p.warning } else { p.text_faint };
        let mut lines = ghost.text.split('\n');
        let first = lines.next().unwrap_or_default().to_owned();
        let rest: Vec<String> = lines.map(str::to_owned).collect();
        let line = move || {
            div()
                .h(over.line_height)
                .flex()
                .items_center()
                .whitespace_nowrap()
        };
        let text = || {
            div()
                .font_family(mono(cx))
                .text_size(px(theme::BODY))
                .text_color(color)
        };
        let below = (!rest.is_empty()).then(|| {
            deferred(
                anchored()
                    .position(point(ghost.left, over.caret.y + over.line_height))
                    .child(
                        text()
                            .bg(p.bg)
                            .pr_2()
                            .children(rest.into_iter().map(|l| line().child(l))),
                    ),
            )
        });
        let label = format!("Suggestion, Tab to accept: {}", ghost.text);
        Some(
            div()
                .child(deferred(
                    anchored().position(over.caret).child(
                        text()
                            .id("ghost-text")
                            .role(Role::Status)
                            .aria_label(label)
                            .child(line().pl(px(1.)).child(first))
                            .test_support(),
                    ),
                ))
                .children(below),
        )
    }

    fn signature(&self, over: &Over, cx: &App) -> Option<impl IntoElement + use<>> {
        let help = over.help.as_ref()?;
        let p = palette(cx);
        let active: Vec<(Range<usize>, HighlightStyle)> = help
            .active
            .and_then(|a| help.params.get(a))
            .filter(|r| help.label.get((*r).clone()).is_some())
            .map(|r| {
                let style = HighlightStyle {
                    color: Some(p.accent_text),
                    underline: Some(UnderlineStyle {
                        thickness: px(1.),
                        ..Default::default()
                    }),
                    ..HighlightStyle::default()
                };
                vec![(r.clone(), style)]
            })
            .unwrap_or_default();
        let above = point(over.caret.x, over.caret.y - px(2.));
        Some(deferred(
            anchored()
                .anchor(Anchor::BottomLeft)
                .position(above)
                .snap_to_window()
                .child(
                    div()
                        .id("signature-help")
                        .role(Role::Tooltip)
                        .aria_label(help.label.clone())
                        .test_support()
                        .px_2()
                        .py_1()
                        .bg(p.bg)
                        .border_1()
                        .border_color(p.border_strong)
                        .rounded(px(6.))
                        .shadow_md()
                        .font_family(mono(cx))
                        .text_size(px(12.))
                        .child(StyledText::new(help.label.clone()).with_highlights(active)),
                ),
        ))
    }
}

/// As wide as the longest row needs, within limits, so that the details end at its right
/// edge and near their names.
fn popup_width(items: &[Suggestion], window: &mut Window) -> Pixels {
    let font = window.text_style().font();
    let measure = |window: &mut Window, text: &str, size: f32| {
        let run = TextRun {
            len: text.len(),
            font: font.clone(),
            color: gpui_kit::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        window
            .text_system()
            .shape_line(text.to_owned().into(), px(size), &[run], None)
            .width
    };
    let mut rows = px(0.);
    for s in items.iter().take(POPUP_SCANNED) {
        let name = measure(window, s.display(), theme::BODY).min(px(320.));
        let detail = match &s.detail {
            Some(d) => measure(window, d, theme::TINY) + px(16.),
            None => px(0.),
        };
        rows = rows.max(name + detail);
    }
    // The kind in front, the gaps and the padding around.
    (rows + px(34. + 8. + 16. + 12.)).clamp(px(POPUP_MIN_WIDTH), px(POPUP_MAX_WIDTH))
}

fn mono(cx: &App) -> gpui_kit::SharedString {
    cx.theme().mono_font_family.clone()
}

/// The message of an underline, with the names that might have been meant.
fn explained(m: &Diagnostic) -> String {
    if m.suggestions.is_empty() {
        m.message.clone()
    } else {
        format!("{}\nDid you mean: {}?", m.message, m.suggestions.join(", "))
    }
}

/// Replaces what differs, so that the change can be undone as typing can.
fn replace(
    state: &mut EditorState,
    text: &str,
    window: &mut Window,
    cx: &mut Context<EditorState>,
) {
    let old = state.value().to_string();
    let same_start: usize = old
        .chars()
        .zip(text.chars())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    let same_end: usize = old[same_start..]
        .chars()
        .rev()
        .zip(text[same_start..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    state.set_selected_range(same_start..old.len() - same_end, cx);
    state.replace(
        text[same_start..text.len() - same_end].to_owned(),
        window,
        cx,
    );
}

fn suggestion_row(
    ix: usize,
    s: &Suggestion,
    selected: bool,
    p: &Palette,
) -> impl StatefulInteractiveElement + IntoElement + use<> {
    let shown = s.display().to_owned();
    let matched: Vec<(Range<usize>, HighlightStyle)> = s
        .matches
        .iter()
        .filter(|r| r.start < r.end && shown.get((*r).clone()).is_some())
        .map(|r| {
            let style = HighlightStyle {
                color: Some(p.accent_text),
                font_weight: Some(gpui_kit::FontWeight::BOLD),
                ..HighlightStyle::default()
            };
            (r.clone(), style)
        })
        .collect();
    let label = match &s.detail {
        Some(detail) => format!("{} {shown}, {detail}", kind_tag(s.kind)),
        None => format!("{} {shown}", kind_tag(s.kind)),
    };
    div()
        .id(("completion-row", ix))
        .role(Role::ListBoxOption)
        .aria_label(label)
        .aria_selected(selected)
        .h(px(ROW_HEIGHT))
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .rounded(px(4.))
        .when(selected, |d| d.bg(p.accent_soft))
        .child(
            div()
                .w(px(34.))
                .flex_shrink_0()
                .text_size(px(11.))
                .text_color(p.text_muted)
                .child(kind_tag(s.kind)),
        )
        .child(
            div()
                .flex_shrink_0()
                .max_w(px(320.))
                .truncate()
                .text_size(px(theme::BODY))
                .child(StyledText::new(shown).with_highlights(matched)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_right()
                .text_size(px(11.))
                .text_color(p.text_muted)
                .when_some(s.detail.clone(), |d, detail| d.child(detail)),
        )
        .test_support()
}

/// A key the presenter is asked about before the editor acts on it.
fn taken<A: Action>(
    key: EditorKey,
    wanted: impl Fn(&A) -> bool + 'static,
    cx: &mut Context<EditorPane>,
) -> impl Fn(&A, &mut Window, &mut App) + 'static {
    cx.listener(move |this: &mut EditorPane, action: &A, window, cx| {
        if wanted(action) {
            this.key(key, window, cx);
        }
    })
}

impl Render for EditorPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let Some((tab, state)) = self.state(cx) else {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(muted("Open a connection to start writing queries", cx))
                .into_any_element();
        };
        self.suggest(tab, window, cx);
        let over = self.over(tab, window, cx);
        let ghost = self.ghost(tab, window, cx);
        let ghost = over
            .as_ref()
            .zip(ghost)
            .and_then(|(o, g)| self.ghost_text(&g, o, cx));
        let popup = over.as_ref().and_then(|o| self.popup(o, window, cx));
        let signature = over.as_ref().and_then(|o| self.signature(o, cx));
        let explanation = self.explanation(tab, cx);
        let problems = self.problems(tab);
        div()
            .id("sql-editor")
            .size_full()
            .bg(p.bg)
            .capture_action(taken::<MoveUp>(EditorKey::Up, |_| true, cx))
            .capture_action(taken::<MoveDown>(EditorKey::Down, |_| true, cx))
            .capture_action(taken::<Escape>(EditorKey::Escape, |_| true, cx))
            .capture_action(taken::<Enter>(
                EditorKey::Enter,
                |e| !e.secondary && !e.shift,
                cx,
            ))
            .capture_action(taken::<IndentInline>(EditorKey::Tab, |_| true, cx))
            .capture_action(taken::<OutdentInline>(EditorKey::BackTab, |_| true, cx))
            .font_family(mono(cx))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                this.point(event.position, cx);
            }))
            .child(
                Editor::new(&state)
                    .h(gpui_kit::relative(1.))
                    .appearance(false)
                    .bordered(false)
                    .aria_label("SQL editor")
                    .accessibility_id("sql-editor-text"),
            )
            .children(ghost)
            .children(popup)
            .children(signature)
            .children(explanation)
            .children(problems)
            .into_any_element()
    }
}
