//! SQL editor widget: `egui::TextEdit` with syntax highlighting, a completion popup, signature
//! help, snippet placeholders and underlines under unknown names.
//!
//! All decisions (what to suggest, when the popup shows, what Enter and Tab do) live in the
//! presenter and `sql-tools`; this file only draws and translates keys.

use std::ops::Range;

use domain::Dialect;
use eframe::egui::{
    self, Color32, FontId, Id, Key, Modifiers, Order, TextFormat,
    text::{CCursor, CCursorRange, LayoutJob},
    text_edit::TextEditState,
};
use sql_tools::{Diagnostic, SignatureHelp, Suggestion, SuggestionKind, SyntaxClass, highlight};
use std::time::Instant;

use client_core::bridge::TabId;
use client_core::keymap::Action;
use client_core::presenter::Presenter;

const POPUP_MAX_HEIGHT: f32 = 220.0;

fn color(class: SyntaxClass, dark: bool) -> Option<Color32> {
    // `None` keeps the default text colour.
    let (d, l) = match class {
        SyntaxClass::Keyword => (
            Color32::from_rgb(86, 156, 214),
            Color32::from_rgb(0, 0, 200),
        ),
        SyntaxClass::Function => (
            Color32::from_rgb(220, 220, 170),
            Color32::from_rgb(120, 80, 0),
        ),
        SyntaxClass::String => (
            Color32::from_rgb(206, 145, 120),
            Color32::from_rgb(163, 21, 21),
        ),
        SyntaxClass::Number => (
            Color32::from_rgb(181, 206, 168),
            Color32::from_rgb(9, 134, 88),
        ),
        SyntaxClass::Comment => (
            Color32::from_rgb(106, 153, 85),
            Color32::from_rgb(0, 128, 0),
        ),
        SyntaxClass::Identifier | SyntaxClass::Punctuation | SyntaxClass::Whitespace => {
            return None;
        }
    };
    Some(if dark { d } else { l })
}

fn highlight_job(ui: &egui::Ui, text: &str, dialect: &Dialect, wrap_width: f32) -> LayoutJob {
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let default = ui.visuals().text_color();
    let dark = ui.visuals().dark_mode;
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap_width;
    for span in highlight(text, dialect) {
        let color = color(span.class, dark).unwrap_or(default);
        job.append(
            &text[span.range],
            0.0,
            TextFormat::simple(FontId { ..font.clone() }, color),
        );
    }
    job
}

fn byte_to_char(text: &str, byte: usize) -> usize {
    text.get(..byte)
        .map_or_else(|| text.chars().count(), |s| s.chars().count())
}

fn char_to_byte(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map_or(text.len(), |(b, _)| b)
}

fn set_cursor(ctx: &egui::Context, id: Id, text: &str, byte: usize) {
    select(ctx, id, text, byte..byte);
}

fn select(ctx: &egui::Context, id: Id, text: &str, bytes: Range<usize>) {
    let mut state = TextEditState::load(ctx, id).unwrap_or_default();
    let at = |byte| CCursor::new(byte_to_char(text, byte));
    state
        .cursor
        .set_char_range(Some(CCursorRange::two(at(bytes.start), at(bytes.end))));
    state.store(ctx, id);
}

/// egui takes focus away on Escape before any widget sees the key. While the editor has
/// something of its own to close, Escape is the editor's, so that typing goes on.
fn claim_escape(ctx: &egui::Context, id: Id, claim: bool) {
    ctx.memory_mut(|m| {
        m.set_focus_lock_filter(
            id,
            egui::EventFilter {
                tab: true,
                horizontal_arrows: true,
                vertical_arrows: true,
                escape: claim,
            },
        );
    });
}

fn text_of(p: &Presenter, tab: TabId) -> String {
    p.tabs
        .iter()
        .find(|t| t.id == tab)
        .map(|t| t.text.clone())
        .unwrap_or_default()
}

/// Puts the cursor after an accepted suggestion, or selects its first placeholder.
fn accept(ctx: &egui::Context, p: &mut Presenter, tab: TabId, id: Id, suggestion: &Suggestion) {
    if let Some(cursor) = p.accept_suggestion(tab, suggestion) {
        let range = p.placeholder(tab).unwrap_or(cursor..cursor);
        // A suggestion without placeholders leaves the cursor at its end.
        let range = if suggestion.placeholders.is_empty() {
            cursor..cursor
        } else {
            range
        };
        select(ctx, id, &text_of(p, tab), range);
    }
}

fn kind_tag(kind: SuggestionKind) -> &'static str {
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

/// Width reserved left of the text for line numbers.
const GUTTER_WIDTH: f32 = 48.0;

/// Line numbers in the left margin, one per logical line (a wrapped line is numbered once).
fn draw_line_numbers(ui: &egui::Ui, output: &egui::text_edit::TextEditOutput) {
    let color = ui.visuals().weak_text_color();
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let x = output.galley_pos.x - 14.0;
    let mut number = 1;
    let mut starts_line = true;
    for placed in &output.galley.rows {
        if starts_line {
            ui.painter().text(
                egui::pos2(x, output.galley_pos.y + placed.pos.y),
                egui::Align2::RIGHT_TOP,
                number.to_string(),
                font.clone(),
                color,
            );
            number += 1;
        }
        starts_line = placed.ends_with_newline;
    }
}

/// Cursor of the editor as of the last frame, as a byte offset.
fn cursor_byte(ctx: &egui::Context, id: Id, text: &str) -> Option<usize> {
    let state = TextEditState::load(ctx, id)?;
    let range = state.cursor.char_range()?;
    Some(char_to_byte(text, range.primary.index.0))
}

/// `height` is the space the editor should fill, so the whole area is clickable.
pub fn show(ui: &mut egui::Ui, p: &mut Presenter, tab: TabId, height: f32) {
    let ctx = ui.ctx().clone();
    let edit_id = ui.make_persistent_id(("editor_text", tab.0));
    let dialect = p.tab_dialect(tab);
    let focused = ctx.memory(|m| m.has_focus(edit_id));

    // 1. Keys that drive the popup and snippets are consumed before the text edit sees them.
    if focused {
        let text = text_of(p, tab);
        if let Some(cursor) = cursor_byte(&ctx, edit_id, &text) {
            if p.fired(Action::Autocomplete) {
                p.request_popup(tab, cursor);
            }
            let shown = p.popup(tab, cursor);
            let key = |modifiers, key| ctx.input_mut(|i| i.consume_key(modifiers, key));
            if !shown.is_empty() {
                let n = shown.len();
                if key(Modifiers::NONE, Key::ArrowDown) {
                    p.move_selection(tab, 1, n);
                }
                if key(Modifiers::NONE, Key::ArrowUp) {
                    p.move_selection(tab, -1, n);
                }
                if key(Modifiers::NONE, Key::Escape) {
                    p.dismiss_popup(tab, cursor);
                }
                // Enter is a new line unless the user asked for a suggestion.
                let entered = p.enter_accepts(tab, cursor) && key(Modifiers::NONE, Key::Enter);
                if entered || key(Modifiers::NONE, Key::Tab) {
                    let chosen = p
                        .selected_tab()
                        .map_or(0, |t| t.completion.selected)
                        .min(n - 1);
                    accept(&ctx, p, tab, edit_id, &shown[chosen]);
                }
            } else if p.placeholder(tab).is_some() {
                // Shift first: a plain Tab would match it too.
                let next = if key(Modifiers::SHIFT, Key::Tab) {
                    p.next_placeholder(tab, true)
                } else if key(Modifiers::NONE, Key::Tab) {
                    p.next_placeholder(tab, false)
                } else {
                    None
                };
                if let Some(range) = next {
                    select(&ctx, edit_id, &text, range);
                }
                if key(Modifiers::NONE, Key::Escape) {
                    p.cancel_placeholders(tab);
                }
            } else if p.inline_ghost(tab, cursor).is_some()
                && key(Modifiers::NONE, Key::Tab)
                && let Some(new_cursor) = p.inline_accept(tab, cursor)
            {
                // LLM ghost text: Tab inserts it. Local completions take priority (above).
                set_cursor(&ctx, edit_id, &text_of(p, tab), new_cursor);
            } else if p.signature_help(tab, cursor).is_some() && key(Modifiers::NONE, Key::Escape) {
                p.dismiss_popup(tab, cursor);
            }
        }
    }

    // 2. The editor itself.
    let line = ui.text_style_height(&egui::TextStyle::Monospace).max(1.0);
    let rows = ((height / line).floor() as usize).max(8);
    let Some(tab_state) = p.tab_mut(tab) else {
        return;
    };
    let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, wrap_width: f32| {
        let job = highlight_job(ui, text.as_str(), &dialect, wrap_width);
        ui.painter().layout_job(job)
    };
    let output = egui::TextEdit::multiline(&mut tab_state.text)
        .id(edit_id)
        .code_editor()
        .hint_text("SELECT ...")
        .frame(egui::Frame::NONE.inner_margin(egui::Margin {
            left: GUTTER_WIDTH as i8,
            right: 12,
            top: 8,
            bottom: 8,
        }))
        .desired_width(f32::INFINITY)
        .desired_rows(rows)
        .layouter(&mut layouter)
        .show(ui);
    draw_line_numbers(ui, &output);

    // 3. Underlines, then the popup, signature help and ghost text, from the state after this
    // frame's edits.
    let text = text_of(p, tab);
    let range = output.cursor_range.filter(|_| output.response.has_focus());
    let cursor = range.map(|r| char_to_byte(&text, r.primary.index.0));
    let marks = p.diagnostics(tab, cursor.unwrap_or_else(|| p.cursor_of(tab)));
    draw_diagnostics(ui, &output, &text, &marks);

    let now = Instant::now();
    let (Some(range), Some(cursor)) = (range, cursor) else {
        // Not editing: stop any inline request and hide ghost text.
        p.inline_tick(now, tab, 0, false, false);
        return;
    };
    p.note_cursor(tab, cursor);
    p.sync_placeholders(tab, cursor);
    draw_placeholders(ui, &output, &text, &p.placeholders(tab));
    let shown = p.popup(tab, cursor);
    if let Some(wake) = p.inline_tick(now, tab, cursor, true, !shown.is_empty()) {
        // egui only repaints on events; ask for a frame when the debounce timer is due.
        ctx.request_repaint_after(wake);
    }
    let cursor_rect = output
        .galley
        .pos_from_cursor(range.primary)
        .translate(output.galley_pos.to_vec2());
    let help = p.signature_help(tab, cursor);
    let hint = p.popup_hint(tab, cursor);
    // After the text edit, which sets its own filter.
    claim_escape(
        &ctx,
        edit_id,
        !shown.is_empty() || help.is_some() || p.placeholder(tab).is_some(),
    );
    if let Some(help) = &help {
        draw_signature(ui, tab, cursor_rect.left_top(), help);
    }
    if shown.is_empty() {
        draw_ghost(ui, p, tab, cursor, &output, range);
        if let Some(hint) = hint {
            popup_area(ui, tab, cursor_rect.left_bottom(), |ui| {
                ui.weak(hint);
            });
        }
        return;
    }
    let selected = p.selected_tab().map_or(0, |t| t.completion.selected);

    let mut clicked: Option<usize> = None;
    popup_area(ui, tab, cursor_rect.left_bottom(), |ui| {
        egui::ScrollArea::vertical()
            .max_height(POPUP_MAX_HEIGHT)
            .min_scrolled_height(POPUP_MAX_HEIGHT)
            .show(ui, |ui| {
                for (i, s) in shown.iter().enumerate() {
                    let row = row(ui, s, i == selected);
                    if i == selected
                        && ctx
                            .input(|i| i.key_pressed(Key::ArrowDown) || i.key_pressed(Key::ArrowUp))
                    {
                        row.scroll_to_me(None);
                    }
                    if row.clicked() {
                        clicked = Some(i);
                    }
                }
            });
        if let Some(doc) = shown.get(selected).and_then(|s| s.doc.as_ref()) {
            ui.separator();
            ui.weak(doc);
        }
        if let Some(hint) = hint {
            ui.weak(hint);
        }
    });
    if let Some(i) = clicked {
        accept(&ctx, p, tab, edit_id, &shown[i]);
        ctx.memory_mut(|m| m.request_focus(edit_id));
    }
}

fn popup_area(ui: &egui::Ui, tab: TabId, at: egui::Pos2, content: impl FnOnce(&mut egui::Ui)) {
    egui::Area::new(ui.make_persistent_id(("completion_popup", tab.0)))
        .order(Order::Foreground)
        .fixed_pos(at + egui::vec2(0.0, 2.0))
        .constrain(true)
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_max_width(520.0);
                content(ui);
            });
        });
}

/// The signature of the current call above the cursor, with the current argument highlighted.
fn draw_signature(ui: &egui::Ui, tab: TabId, at: egui::Pos2, help: &SignatureHelp) {
    let active = help.active.and_then(|a| help.params.get(a)).cloned();
    egui::Area::new(ui.make_persistent_id(("signature_help", tab.0)))
        .order(Order::Foreground)
        .pivot(egui::Align2::LEFT_BOTTOM)
        .fixed_pos(at - egui::vec2(0.0, 2.0))
        .constrain(true)
        .interactable(false)
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.label(highlighted(
                    ui,
                    &help.label,
                    active.as_slice(),
                    ui.visuals().text_color(),
                ));
            });
        });
}

/// Monospace text with some byte ranges in the accent colour and underlined.
fn highlighted(ui: &egui::Ui, text: &str, ranges: &[Range<usize>], color: Color32) -> LayoutJob {
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let plain = TextFormat::simple(font.clone(), color);
    let accent = ui.visuals().hyperlink_color;
    let mut marked = TextFormat::simple(font, accent);
    marked.underline = egui::Stroke::new(1.0, accent);
    let mut job = LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    let mut at = 0;
    for r in ranges {
        if let (Some(before), Some(inside)) = (text.get(at..r.start), text.get(r.clone())) {
            job.append(before, 0.0, plain.clone());
            job.append(inside, 0.0, marked.clone());
            at = r.end;
        }
    }
    job.append(&text[at..], 0.0, plain);
    job
}

/// Where a range of one line is on screen.
fn rect_of(
    output: &egui::text_edit::TextEditOutput,
    text: &str,
    range: &Range<usize>,
) -> egui::Rect {
    let at = |byte| {
        output
            .galley
            .pos_from_cursor(CCursor::new(byte_to_char(text, byte)))
            .translate(output.galley_pos.to_vec2())
    };
    let (start, end) = (at(range.start), at(range.end));
    let right = end.left().max(start.left() + 6.0);
    egui::Rect::from_min_max(start.left_top(), egui::pos2(right, start.bottom()))
}

/// Underlines names that are wrong, and explains on hover.
fn draw_diagnostics(
    ui: &egui::Ui,
    output: &egui::text_edit::TextEditOutput,
    text: &str,
    marks: &[Diagnostic],
) {
    let color = ui.visuals().error_fg_color;
    let pointer = ui.input(|i| i.pointer.hover_pos());
    for mark in marks {
        let rect = rect_of(output, text, &mark.range);
        // A zigzag under the name.
        let mut points = Vec::new();
        let (mut x, mut up) = (rect.left(), false);
        while x <= rect.right() {
            points.push(egui::pos2(x, rect.bottom() - if up { 2.0 } else { 0.0 }));
            x += 2.0;
            up = !up;
        }
        ui.painter()
            .add(egui::Shape::line(points, egui::Stroke::new(1.0, color)));
        if pointer.is_some_and(|p| rect.contains(p)) {
            egui::Response::clone(&output.response).on_hover_ui_at_pointer(|ui| {
                ui.label(&mark.message);
                if !mark.suggestions.is_empty() {
                    ui.weak(format!("Did you mean: {}?", mark.suggestions.join(", ")));
                }
            });
        }
    }
}

fn draw_placeholders(
    ui: &egui::Ui,
    output: &egui::text_edit::TextEditOutput,
    text: &str,
    stops: &[Range<usize>],
) {
    let stroke = egui::Stroke::new(1.0, ui.visuals().hyperlink_color);
    for stop in stops {
        ui.painter().rect_stroke(
            rect_of(output, text, stop),
            2.0,
            stroke,
            egui::StrokeKind::Outside,
        );
    }
}

fn row(ui: &mut egui::Ui, s: &Suggestion, selected: bool) -> egui::Response {
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let weak = ui.visuals().weak_text_color();
    let color = ui.visuals().text_color();
    let mut job = LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    let tag = format!("{:<5}", kind_tag(s.kind));
    job.append(&tag, 0.0, TextFormat::simple(font.clone(), weak));
    for section in highlighted(ui, s.display(), &s.matches, color).sections {
        let text = &s.display()[section.byte_range.start.0..section.byte_range.end.0];
        job.append(text, 0.0, section.format);
    }
    if let Some(detail) = &s.detail {
        // The statement of a snippet or the columns of an expansion can be long.
        let mut short: String = detail.chars().take(48).collect();
        if short.len() < detail.len() {
            short.push_str("...");
        }
        job.append(&short, 16.0, TextFormat::simple(font, weak));
    }
    let response = ui.selectable_label(selected, job);
    match &s.detail {
        Some(detail) => response.on_hover_text(detail),
        None => response,
    }
}

/// LLM ghost text, drawn in a muted colour right after the cursor (a warning colour when the
/// statement it would complete is not a plain read). It is not part of the text until accepted.
fn draw_ghost(
    ui: &egui::Ui,
    p: &Presenter,
    tab: TabId,
    cursor: usize,
    output: &egui::text_edit::TextEditOutput,
    range: CCursorRange,
) {
    let Some(ghost) = p.inline_ghost(tab, cursor) else {
        return;
    };
    let pos = output.galley.pos_from_cursor(range.primary).left_top() + output.galley_pos.to_vec2();
    let color = match ghost.safety {
        Some(application::llm::StatementKind::Read) | None => ui.visuals().weak_text_color(),
        Some(_) => ui.visuals().warn_fg_color,
    };
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let galley = ui
        .painter()
        .layout(ghost.text.clone(), font, color, f32::INFINITY);
    ui.painter().galley(pos, galley, color);
}
