//! The results under the editor: the virtualized grid with staged row edits, its toolbar,
//! filter, pending-changes bar and footer. What may be edited is the presenter's decision.

use std::collections::HashMap;

use client_core::TabId;
use client_core::keymap::Action;
use client_core::presenter::{GridState, NULL_TEXT, Presenter, TabState};
use domain::{QueryResult, Value};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::table::{Column, DataTable, TableDelegate, TableEvent, TableState};
use gpui_kit::component::{Disableable as _, Sizable as _, StyledExt as _};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, ClipboardItem, Context, Entity, Focusable as _, IntoElement, KeyDownEvent, Render, Role,
    Stateful, Subscription, TestSupportExt as _, Window, div, px,
};

use crate::keys;
use crate::model::{Changed, Model};
use crate::theme::palette;
use crate::widgets::{busy, hint, icon, muted, said};

const CHECK_WIDTH: f32 = 36.;
const COLUMN_WIDTH: f32 = 160.;

/// The rows and columns of one result, as the table draws them.
pub(crate) struct Grid {
    model: Entity<Model>,
    tab: TabId,
    draft: Entity<InputState>,
    columns: Vec<Column>,
    /// Indexes into the result's rows that the filter leaves.
    rows: Vec<usize>,
}

fn result_of(p: &Presenter, tab: TabId) -> Option<(&QueryResult, &GridState)> {
    let t = p.tabs.iter().find(|t| t.id == tab)?;
    match &t.state {
        TabState::Done(r) => Some((r, &t.grid)),
        _ => None,
    }
}

fn copy(model: &Entity<Model>, cx: &mut App, f: impl FnOnce(&mut Presenter) -> Option<String>) {
    let text = model.update(cx, |m, cx| m.act(cx, f));
    if let Some(text) = text {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }
}

/// What the menu of one cell offers.
fn cell_menu(
    model: &Entity<Model>,
    tab: TabId,
    row: usize,
    col: usize,
    menu: PopupMenu,
    cx: &mut App,
) -> PopupMenu {
    let editable = model.update(cx, |m, _| m.cached().cell_is_editable(tab, row, col));
    let (view, copied, edit) = (model.clone(), model.clone(), model.clone());
    let whole = model.clone();
    menu.item(PopupMenuItem::new("View value").on_click(move |_, _, cx| {
        view.update(cx, |m, cx| m.act(cx, |p| p.view_cell(tab, row, col)));
    }))
    .item(PopupMenuItem::new("Copy cell").on_click(move |_, _, cx| {
        copy(&copied, cx, |p| p.copy_cell(tab, row, col));
    }))
    .item(PopupMenuItem::new("Copy row").on_click(move |_, _, cx| {
        copy(&whole, cx, |p| p.copy_row(tab, row));
    }))
    .item(
        PopupMenuItem::new("Edit cell")
            .disabled(!editable)
            .on_click(move |_, _, cx| {
                edit.update(cx, |m, cx| m.act(cx, |p| p.begin_cell_edit(tab, row, col)));
            }),
    )
}

impl TableDelegate for Grid {
    fn columns_count(&self, _: &App) -> usize {
        self.columns.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        self.columns[col_ix].clone()
    }

    fn render_th(
        &mut self,
        col_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let p = palette(cx);
        if col_ix == 0 {
            let presenter = self.model.read(cx).presenter();
            let all = result_of(presenter, self.tab).is_some_and(|(_, g)| {
                !self.rows.is_empty() && self.rows.iter().all(|r| g.selected.contains(r))
            });
            let (model, tab) = (self.model.clone(), self.tab);
            return centred()
                .child(
                    Checkbox::new("select-all")
                        .small()
                        .checked(all)
                        .accessibility_label("Select all rows")
                        .on_change(move |_, _, cx| {
                            model.update(cx, |m, cx| m.act(cx, |p| p.toggle_select_all(tab)));
                        }),
                )
                .into_any_element();
        }
        let name = self.columns[col_ix].name.clone();
        let data_type = result_of(self.model.read(cx).presenter(), self.tab)
            .and_then(|(r, _)| r.columns.get(col_ix - 1))
            .map(|c| c.data_type.0.clone())
            .unwrap_or_default();
        said(("column", col_ix), name)
            .px_2()
            .truncate()
            .text_color(p.text_muted)
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(data_type.clone()).build(window, cx)
            })
            .into_any_element()
    }

    fn render_tr(
        &mut self,
        row_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<gpui_kit::Div> {
        let p = palette(cx);
        let row = self.rows.get(row_ix).copied();
        let grid = result_of(self.model.read(cx).presenter(), self.tab).map(|(_, g)| g);
        let fill = row.zip(grid).and_then(|(r, g)| {
            if g.deleted.contains(&r) {
                Some(p.danger_soft)
            } else {
                g.selected.contains(&r).then_some(p.accent_soft)
            }
        });
        div()
            .id(("row", row_ix))
            .when_some(fill, |d, fill| d.bg(fill))
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let p = palette(cx);
        let tab = self.tab;
        let Some(&row) = self.rows.get(row_ix) else {
            return div().into_any_element();
        };
        let presenter = self.model.read(cx).presenter();
        let Some((result, grid)) = result_of(presenter, tab) else {
            return div().into_any_element();
        };
        let deleted = grid.deleted.contains(&row);
        if col_ix == 0 {
            let ticked = grid.selected.contains(&row);
            let model = self.model.clone();
            return centred()
                .child(
                    Checkbox::new(("select-row", row))
                        .small()
                        .checked(ticked)
                        .accessibility_label(format!("Select row {}", row + 1))
                        .on_change(move |_, _, cx| {
                            model
                                .update(cx, |m, cx| m.act(cx, |p| p.toggle_row_selected(tab, row)));
                        }),
                )
                .into_any_element();
        }
        let col = col_ix - 1;
        if grid.editing == Some((row, col)) {
            return div()
                .size_full()
                .flex()
                .items_center()
                .px_1()
                .child(
                    Input::new(&self.draft)
                        .small()
                        .aria_label(format!(
                            "New value of {}",
                            result.columns.get(col).map_or("", |c| c.name.as_str())
                        ))
                        .accessibility_id("cell-editor"),
                )
                .into_any_element();
        }
        let value = result.rows.get(row).and_then(|r| r.get(col));
        let staged = grid.edits.get(&(row, col));
        let (mut text, null) = match (staged, value) {
            (Some(s), _) => (s.clone(), s == NULL_TEXT),
            (None, Some(v)) if !v.is_null() => (v.display(), false),
            _ => (NULL_TEXT.to_owned(), true),
        };
        // A cell is one line.
        if text.contains(['\n', '\r']) {
            text = text.replace(['\n', '\r'], " ");
        }
        let number = matches!(value, Some(Value::Int(_) | Value::Float(_)));
        let model = self.model.clone();
        said(("cell", row * 10_000 + col), text.clone())
            .aria_label(spoken_label(&text, deleted, staged.is_some()))
            .size_full()
            .px_2()
            .flex()
            .items_center()
            .overflow_hidden()
            .when(number, |d| d.font_family(mono(cx)))
            .when(null, |d| d.italic().text_color(p.text_muted))
            .when(staged.is_some(), |d| {
                d.bg(p.warning_soft).text_color(p.text)
            })
            .when(deleted, |d| d.line_through().text_color(p.danger))
            .context_menu(move |menu, _, cx| cell_menu(&model, tab, row, col, menu, cx))
            .into_any_element()
    }

    fn cell_text(&self, row_ix: usize, col_ix: usize, cx: &App) -> String {
        let presenter = self.model.read(cx).presenter();
        self.rows
            .get(row_ix)
            .zip(col_ix.checked_sub(1))
            .and_then(|(&row, col)| {
                let (result, _) = result_of(presenter, self.tab)?;
                Some(result.rows.get(row)?.get(col)?.display())
            })
            .unwrap_or_default()
    }
}

/// A cell's content in the middle of its height.
fn centred() -> gpui_kit::Div {
    div().size_full().flex().items_center()
}

fn spoken_label(text: &str, deleted: bool, staged: bool) -> gpui_kit::SharedString {
    if deleted {
        format!("{text}, marked for deletion").into()
    } else if staged {
        format!("{text}, changed, not applied").into()
    } else {
        text.to_owned().into()
    }
}

fn mono(cx: &App) -> gpui_kit::SharedString {
    use gpui_kit::component::ActiveTheme as _;
    cx.theme().mono_font_family.clone()
}

struct Table {
    revision: u64,
    /// The filter the rows shown were picked with: going through a large result again on
    /// every change would be wasted.
    filter: String,
    state: Entity<TableState<Grid>>,
    _subscription: Subscription,
}

pub(crate) struct Results {
    model: Entity<Model>,
    tables: HashMap<TabId, Table>,
    filter: Entity<InputState>,
    /// The text of the cell being edited.
    draft: Entity<InputState>,
    editing: Option<(TabId, usize, usize)>,
    filter_shown: bool,
    _subscriptions: Vec<Subscription>,
}

impl Results {
    pub fn new(model: Entity<Model>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter rows (any column)"));
        let draft = cx.new(|cx| InputState::new(window, cx));
        let subscriptions = vec![
            cx.subscribe_in(&model, window, |this, _, changed: &Changed, window, cx| {
                if *changed == Changed::All {
                    this.sync(window, cx);
                }
            }),
            cx.subscribe(&filter, |this, filter, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let text = filter.read(cx).value().to_string();
                    if let Some(tab) = this.model.read(cx).presenter().selected {
                        this.model
                            .update(cx, |m, cx| m.act(cx, |p| p.set_filter(tab, text)));
                    }
                }
            }),
            cx.subscribe_in(
                &draft,
                window,
                |this, draft, event: &InputEvent, window, cx| {
                    let Some((tab, ..)) = this.editing else {
                        return;
                    };
                    match event {
                        InputEvent::Change => {
                            let text = draft.read(cx).value().to_string();
                            this.model
                                .update(cx, |m, cx| m.act(cx, |p| p.set_draft(tab, text)));
                        }
                        InputEvent::PressEnter { .. } => {
                            this.finish(true, window, cx);
                        }
                        InputEvent::Blur => {
                            this.finish(true, window, cx);
                        }
                        InputEvent::Focus => {}
                    }
                },
            ),
        ];
        let mut this = Self {
            model,
            tables: HashMap::new(),
            filter,
            draft,
            editing: None,
            filter_shown: false,
            _subscriptions: subscriptions,
        };
        this.sync(window, cx);
        this
    }

    /// Puts the keyboard in the grid, on its first cell when none is selected yet.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let tab = self.model.read(cx).presenter().selected;
        let Some(table) = tab.and_then(|t| self.tables.get(&t)) else {
            return false;
        };
        let state = table.state.clone();
        state.update(cx, |s, cx| {
            if s.selected_cell().is_none() && !s.delegate().rows.is_empty() {
                s.set_selected_cell(0, 1, cx);
            }
        });
        state.focus_handle(cx).focus(window, cx);
        true
    }

    /// Ends the cell edit, keeping or dropping what was typed.
    fn finish(&mut self, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((tab, ..)) = self.editing.take() else {
            return;
        };
        let focused = self.draft.focus_handle(cx).is_focused(window);
        self.model.update(cx, |m, cx| {
            m.act(cx, |p| {
                if keep {
                    p.commit_cell_edit(tab);
                } else {
                    p.cancel_cell_edit(tab);
                }
            });
        });
        // Back to the grid, so that the keyboard goes on from the cell.
        if focused && let Some(table) = self.tables.get(&tab) {
            table.state.focus_handle(cx).focus(window, cx);
        }
    }

    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let presenter = self.model.read(cx).presenter();
        let live: Vec<TabId> = presenter.tabs.iter().map(|t| t.id).collect();
        self.tables.retain(|id, _| live.contains(id));
        let Some(tab) = presenter.selected else {
            cx.notify();
            return;
        };
        let Some(t) = presenter.tabs.iter().find(|t| t.id == tab) else {
            return;
        };
        let editing = t.grid.editing.map(|(r, c)| (tab, r, c));
        let draft = t.grid.draft.clone();
        let filter = (t.grid.filter_open, t.grid.filter.clone());
        let columns: Option<Vec<String>> = match &t.state {
            TabState::Done(r) if !r.columns.is_empty() => {
                Some(r.columns.iter().map(|c| c.name.clone()).collect())
            }
            _ => None,
        };
        let revision = t.result_revision;
        let stale = self
            .tables
            .get(&tab)
            .is_none_or(|t| t.revision != revision || t.filter != filter.1);
        let rows = stale.then(|| presenter.visible_rows(tab));
        match columns {
            None => {
                self.tables.remove(&tab);
            }
            Some(names) => {
                if self.tables.get(&tab).is_none_or(|t| t.revision != revision) {
                    let table = self.table(tab, revision, names, window, cx);
                    self.tables.insert(tab, table);
                }
                if let Some(table) = self.tables.get_mut(&tab) {
                    table.filter.clone_from(&filter.1);
                    table.state.update(cx, |state, cx| {
                        if let Some(rows) = rows
                            && state.delegate().rows != rows
                        {
                            state.delegate_mut().rows = rows;
                            state.refresh(cx);
                        }
                        cx.notify();
                    });
                }
            }
        }
        if self.filter.read(cx).value() != filter.1 {
            self.filter
                .update(cx, |s, cx| s.set_value(filter.1.clone(), window, cx));
        }
        if filter.0 && !self.filter_shown {
            self.filter.update(cx, |s, cx| s.focus(window, cx));
        }
        self.filter_shown = filter.0;
        if editing != self.editing {
            self.editing = editing;
            if editing.is_some() {
                self.draft.update(cx, |s, cx| {
                    s.set_value(draft, window, cx);
                    s.focus(window, cx);
                });
            }
        }
        cx.notify();
    }

    fn table(
        &self,
        tab: TabId,
        revision: u64,
        names: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Table {
        let mut columns = vec![
            Column::new("select", "")
                .width(px(CHECK_WIDTH))
                .resizable(false)
                .movable(false)
                .selectable(false),
        ];
        columns.extend(names.into_iter().enumerate().map(|(i, name)| {
            // No padding of the table's own: the content pads itself, so that the fill of a
            // changed value covers the whole cell.
            Column::new(format!("c{i}"), name)
                .p_0()
                .width(px(COLUMN_WIDTH))
                .min_width(px(48.))
                .max_width(px(1200.))
                .movable(false)
        }));
        let grid = Grid {
            model: self.model.clone(),
            tab,
            draft: self.draft.clone(),
            columns,
            rows: self.model.read(cx).presenter().visible_rows(tab),
        };
        let state = cx.new(|cx| {
            TableState::new(grid, window, cx)
                .cell_selectable(true)
                .row_header(false)
                .row_selectable(false)
                .col_selectable(false)
                .col_movable(false)
                .sortable(false)
        });
        let subscription = cx.subscribe(&state, move |this, state, event: &TableEvent, cx| {
            if let TableEvent::DoubleClickedCell(row_ix, col_ix) = *event {
                let row = state.read(cx).delegate().rows.get(row_ix).copied();
                if let Some((row, col)) = row.zip(col_ix.checked_sub(1)) {
                    this.model
                        .update(cx, |m, cx| m.act(cx, |p| p.open_cell(tab, row, col)));
                }
            }
        });
        Table {
            revision,
            filter: String::new(),
            state,
            _subscription: subscription,
        }
    }

    /// The cell the keyboard is on: the result's row and column.
    fn cell(&self, tab: TabId, cx: &App) -> Option<(usize, Option<usize>)> {
        let state = self.tables.get(&tab)?.state.read(cx);
        let (row_ix, col_ix) = state.selected_cell()?;
        let row = *state.delegate().rows.get(row_ix)?;
        Some((row, col_ix.checked_sub(1)))
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.model.read(cx).presenter().selected else {
            return;
        };
        // A text box has its own keys.
        if self.editing.is_some() || self.filter.focus_handle(cx).is_focused(window) {
            return;
        }
        let k = &event.keystroke;
        let cell = self.cell(tab, cx);
        let deletion = self
            .model
            .read(cx)
            .presenter()
            .keymap
            .bindings(Action::StageDeletion)
            .iter()
            .any(|s| keys::matches(s, k));
        if deletion {
            self.model
                .update(cx, |m, cx| m.act(cx, |p| p.stage_delete_selected(tab)));
        } else if keys::command(&k.modifiers) && k.key == "c" {
            let ticked = result_of(self.model.read(cx).presenter(), tab)
                .is_some_and(|(_, g)| !g.selected.is_empty());
            let model = self.model.clone();
            match cell {
                Some((row, Some(col))) if !ticked => {
                    copy(&model, cx, |p| p.copy_cell(tab, row, col));
                }
                _ => copy(&model, cx, |p| p.copy_ticked(tab)),
            }
        } else {
            let Some((row, col)) = cell else { return };
            let plain = !k.modifiers.modified();
            match (k.key.as_str(), col) {
                ("enter", Some(col)) if plain => {
                    self.model
                        .update(cx, |m, cx| m.act(cx, |p| p.open_cell(tab, row, col)));
                }
                ("enter", Some(col)) if k.modifiers.alt => {
                    self.model
                        .update(cx, |m, cx| m.act(cx, |p| p.view_cell(tab, row, col)));
                }
                ("f2", Some(col)) if plain => {
                    self.model
                        .update(cx, |m, cx| m.act(cx, |p| p.begin_cell_edit(tab, row, col)));
                }
                ("space", _) if plain => {
                    self.model
                        .update(cx, |m, cx| m.act(cx, |p| p.toggle_row_selected(tab, row)));
                }
                _ => return,
            }
        }
        cx.stop_propagation();
    }

    /// A button that tells the presenter something about the tab.
    fn on_tab(
        model: &Entity<Model>,
        tab: TabId,
        f: fn(&mut Presenter, TabId),
    ) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static + use<> {
        let model = model.clone();
        move |_, _, cx| {
            model.update(cx, |m, cx| m.act(cx, |p| f(p, tab)));
        }
    }

    fn toolbar(&mut self, tab: TabId, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let editable = self
            .model
            .update(cx, |m, _| m.cached().grid_source(tab))
            .is_some();
        let presenter = self.model.read(cx).presenter();
        let Some((result, grid)) = result_of(presenter, tab) else {
            return div();
        };
        let (count, ms, ticked) = (
            result.rows.len(),
            result.elapsed.as_millis(),
            grid.selected.len(),
        );
        let any = ticked > 0;
        let tool = |id: &'static str, name: &'static str, label: &'static str| {
            Button::new(id)
                .outline()
                .small()
                .accessibility_label(label)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .child(icon(name).xsmall())
                        .child(label),
                )
        };
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .px_3()
            .py_1()
            .flex_shrink_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().font_bold().child("Results"))
                    .child(
                        said("result-count", count.to_string())
                            .px_1p5()
                            .rounded(px(4.))
                            .bg(p.surface)
                            .text_color(p.text_muted),
                    )
                    .child(said("result-time", format!("\u{2713}  {ms} ms")).text_color(p.success)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        said("ticked-count", format!("{ticked} selected"))
                            .text_size(px(12.))
                            .text_color(p.text_muted),
                    )
                    .child(
                        tool("copy-rows", "copy", "Copy")
                            .disabled(!any)
                            .tooltip("Copy the ticked rows (Ctrl+C)")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let model = this.model.clone();
                                copy(&model, cx, |p| p.copy_ticked(tab));
                            })),
                    )
                    .child(
                        tool("edit-row", "pencil", "Edit")
                            .disabled(!(any && editable))
                            .on_click(Self::on_tab(&self.model, tab, Presenter::edit_selected_row)),
                    )
                    .child(
                        tool("delete-rows", "trash", "Delete")
                            .disabled(!(any && editable))
                            .tooltip(if editable {
                                "Mark the ticked rows for deletion; nothing is deleted until you \
                                 apply"
                            } else {
                                "Only a plain SELECT from one table with a primary key can be edited, on a connection that is not read-only"
                            })
                            .on_click(Self::on_tab(
                                &self.model,
                                tab,
                                Presenter::stage_delete_selected,
                            )),
                    )
                    .child(div().w(px(1.)).h(px(18.)).bg(p.border))
                    .child(
                        tool("filter-rows", "funnel", "Filter").on_click(Self::on_tab(
                            &self.model,
                            tab,
                            Presenter::toggle_filter,
                        )),
                    )
                    .child(
                        tool("export-rows", "download", "Export...").on_click(Self::on_tab(
                            &self.model,
                            tab,
                            |p, _| p.open_export_dialog(),
                        )),
                    )
                    .child(
                        tool("refresh-rows", "refresh-cw", "Refresh").on_click(Self::on_tab(
                            &self.model,
                            tab,
                            Presenter::refresh_results,
                        )),
                    ),
            )
    }

    fn pending(&self, tab: TabId, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let p = palette(cx);
        let presenter = self.model.read(cx).presenter();
        let (count, detail) = presenter.pending_summary(tab)?;
        let shortcut = presenter.keymap.hint(Action::ReviewChanges);
        Some(
            div()
                .id("pending-changes")
                .role(Role::Status)
                .aria_label(format!("{count}: {detail}"))
                .test_support()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .px_3()
                .py_1p5()
                .flex_shrink_0()
                .border_t_1()
                .border_color(p.border)
                .bg(p.warning_soft)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(
                            div()
                                .font_bold()
                                .text_color(p.warning)
                                .child(format!("\u{25CF} {count}")),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(p.text_muted)
                                .child(detail),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            Button::new("discard-changes")
                                .ghost()
                                .small()
                                .label("Discard")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.model.update(cx, |m, cx| {
                                        m.act(cx, |p| p.discard_changes(tab));
                                    });
                                })),
                        )
                        .child(
                            Button::new("review-changes")
                                .primary()
                                .small()
                                .accessibility_label("Review & apply")
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child("Review & apply")
                                        .children(hint(shortcut, gpui_kit::white().opacity(0.8))),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.model.update(cx, |m, cx| {
                                        m.act(cx, |p| p.open_review(tab));
                                    });
                                })),
                        ),
                ),
        )
    }

    fn footer(&self, tab: TabId, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let p = palette(cx);
        let footer = self
            .model
            .update(cx, |m, _| m.cached().results_footer(tab))?;
        Some(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .px_3()
                .py_1()
                .flex_shrink_0()
                .border_t_1()
                .border_color(p.border)
                .text_size(px(11.))
                .text_color(p.text_muted)
                .child(
                    div()
                        .flex()
                        .gap_3()
                        .child(said("results-showing", footer.showing))
                        .when_some(footer.limited, |d, limited| {
                            d.child(said("results-limited", limited).text_color(p.warning))
                        }),
                )
                .child(said("results-hint", footer.hint).truncate()),
        )
    }
}

impl Render for Results {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let base = div()
            .id("results")
            .role(Role::Region)
            .aria_label("Results")
            .size_full()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(p.border)
            .bg(p.bg);
        let presenter = self.model.read(cx).presenter();
        let Some(tab) = presenter.selected else {
            return base.test_support().into_any_element();
        };
        let Some(t) = presenter.tabs.iter().find(|t| t.id == tab) else {
            return base.test_support().into_any_element();
        };
        let message = |d: Stateful<gpui_kit::Div>, child: gpui_kit::AnyElement| {
            d.child(div().p_3().child(child))
                .test_support()
                .into_any_element()
        };
        match &t.state {
            TabState::Idle => {
                return message(
                    base,
                    muted("Run a query to see results", cx).into_any_element(),
                );
            }
            TabState::Running => return message(base, busy("Running...", cx).into_any_element()),
            TabState::Failed(error) => {
                let error = error.clone();
                let ai = presenter.features.ai;
                let fix = ai.then(|| {
                    Button::new("fix-with-ai")
                        .outline()
                        .small()
                        .label("Fix with AI")
                        .on_click(crate::forms::telling(
                            &self.model,
                            Presenter::ai_fix_last_error,
                        ))
                });
                return message(
                    base,
                    div()
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap_2()
                        .child(
                            said("query-error", error)
                                .text_color(p.danger)
                                .whitespace_normal(),
                        )
                        .children(fix)
                        .into_any_element(),
                );
            }
            TabState::Done(r) if r.columns.is_empty() => {
                let text = format!(
                    "{} row(s) affected in {} ms",
                    r.rows_affected.unwrap_or(0),
                    r.elapsed.as_millis()
                );
                return message(base, said("rows-affected", text).into_any_element());
            }
            TabState::Done(_) => {}
        }
        let filter_open = t.grid.filter_open;
        let table = self.tables.get(&tab).map(|t| t.state.clone());
        let toolbar = self.toolbar(tab, cx);
        let pending = self.pending(tab, cx);
        let footer = self.footer(tab, cx);
        base.child(toolbar)
            .when(filter_open, |d| {
                d.child(
                    div().px_3().pb_1().flex_shrink_0().child(
                        Input::new(&self.filter)
                            .small()
                            .aria_label("Filter rows")
                            .prefix(icon("search").xsmall().text_color(p.text_muted)),
                    ),
                )
            })
            .child(
                div()
                    .id("result-grid")
                    .flex_1()
                    .min_h_0()
                    .capture_key_down(cx.listener(Self::key))
                    .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                        if this.editing.is_some() {
                            cx.stop_propagation();
                            this.finish(false, window, cx);
                        }
                    }))
                    .when_some(table, |d, table| {
                        d.child(DataTable::new(&table).bordered(false))
                    }),
            )
            .children(pending)
            .children(footer)
            .test_support()
            .into_any_element()
    }
}
