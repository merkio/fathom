//! The explorer: the presenter's tree of instances, databases, schemas and tables, drawn with
//! the library's virtualized tree.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use client_core::presenter::{ExplorerItem, ExplorerKey, ExplorerKind};
use gpui_kit::base::actions::Confirm;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::tree::{Tree, TreeEvent, TreeItem, TreeState};
use gpui_kit::component::{Icon, IconName, Sizable as _, StyledExt as _};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Entity, Focusable as _, IntoElement, Render, Role, SharedString, Subscription,
    TestSupportExt as _, Window, div, px,
};

use crate::keys;
use crate::model::{Changed, Model};
use crate::theme::{self, palette};
use crate::widgets::icon;

/// The presenter's rows by the id the tree knows them under.
type Rows = Rc<RefCell<HashMap<SharedString, ExplorerItem>>>;

pub(crate) struct Explorer {
    model: Entity<Model>,
    tree: Entity<TreeState>,
    rows: Rows,
    /// The tree as last built, to rebuild only when it differs.
    shown: Vec<ExplorerItem>,
    _subscriptions: Vec<Subscription>,
}

fn id_of(key: &ExplorerKey) -> SharedString {
    format!("{key:?}").into()
}

/// What a row is called, for the screen and for assistive technology.
fn label_of(item: &ExplorerItem) -> String {
    match (&item.kind, &item.detail) {
        (ExplorerKind::Instance { .. } | ExplorerKind::Database { .. }, Some(detail)) => {
            format!("{}, {detail}", item.label)
        }
        (ExplorerKind::Group { count }, _) => format!("{}, {count}", item.label),
        (ExplorerKind::Column { primary }, Some(detail)) => {
            let key = if *primary { ", primary key" } else { "" };
            format!("{}, {detail}{key}", item.label)
        }
        (ExplorerKind::Table { picked: true, .. }, _) => {
            format!("{}, selected for export", item.label)
        }
        _ => item.label.clone(),
    }
}

fn tree_item(item: &ExplorerItem, rows: &mut HashMap<SharedString, ExplorerItem>) -> TreeItem {
    let id = id_of(&item.key);
    let children: Vec<TreeItem> = item.children.iter().map(|c| tree_item(c, rows)).collect();
    let flat = ExplorerItem {
        children: Vec::new(),
        ..item.clone()
    };
    rows.insert(id.clone(), flat);
    TreeItem::new(id, label_of(item))
        // A folded table has no children yet, and unfolds all the same.
        .folder(item.expandable)
        .expanded(item.expanded)
        .children(children)
}

impl Explorer {
    pub fn new(model: Entity<Model>, cx: &mut Context<Self>) -> Self {
        let tree = cx.new(|cx| TreeState::new(cx));
        let subscriptions = vec![
            cx.subscribe(&model, |this, _, changed: &Changed, cx| {
                if *changed == Changed::All {
                    this.sync(cx);
                }
            }),
            cx.subscribe(&tree, |this, _, event: &TreeEvent, cx| {
                let (id, open) = match event {
                    TreeEvent::Expanded(id) => (id, true),
                    TreeEvent::Collapsed(id) => (id, false),
                };
                let key = this.rows.borrow().get(id).map(|i| i.key.clone());
                if let Some(key) = key {
                    this.model.update(cx, |m, cx| {
                        m.act(cx, |p| p.set_explorer_expanded(&key, open));
                    });
                }
            }),
        ];
        let mut this = Self {
            model,
            tree,
            rows: Rows::default(),
            shown: Vec::new(),
            _subscriptions: subscriptions,
        };
        this.sync(cx);
        this
    }

    /// Puts the keyboard in the tree, on its first row when none is selected yet.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.shown.is_empty() {
            return false;
        }
        self.tree.update(cx, |s, cx| {
            if s.selected_index().is_none() {
                s.set_selected_index(Some(0), cx);
            }
            s.focus(window, cx);
        });
        true
    }

    pub fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.tree.focus_handle(cx).contains_focused(window, cx)
    }

    /// Takes the presenter's tree; redraws only when it has changed.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let items = self.model.read(cx).presenter().explorer_tree();
        if items == self.shown {
            return;
        }
        let mut rows = HashMap::new();
        let tree: Vec<TreeItem> = items.iter().map(|i| tree_item(i, &mut rows)).collect();
        *self.rows.borrow_mut() = rows;
        self.shown = items;
        self.tree.update(cx, |state, cx| {
            let selected = state.selected_item().map(|i| i.id.clone());
            state.set_items(tree, cx);
            if let Some(ix) = selected.and_then(|id| state.index_of(&id)) {
                state.set_selected_index(Some(ix), cx);
            }
        });
        cx.notify();
    }

    fn activate(&mut self, id: &SharedString, cx: &mut Context<Self>) {
        let item = self.rows.borrow().get(id).cloned();
        if let Some(item) = item {
            self.model.update(cx, |m, cx| {
                m.act(cx, |p| p.activate_explorer(&item));
            });
        }
    }

    /// A click on a table's row, away from its arrow: Ctrl picks it for exporting with
    /// others, else it is opened.
    fn click_table(&mut self, id: &SharedString, pick: bool, cx: &mut Context<Self>) {
        let ix = self.tree.read(cx).index_of(id);
        self.tree.update(cx, |s, cx| s.set_selected_index(ix, cx));
        if pick {
            self.toggle_picked(id, cx);
        } else {
            self.activate(id, cx);
        }
    }

    fn toggle_picked(&mut self, id: &SharedString, cx: &mut Context<Self>) -> bool {
        let key = self.rows.borrow().get(id).map(|i| i.key.clone());
        let Some(ExplorerKey::Table(session, schema, table)) = key else {
            return false;
        };
        self.model.update(cx, |m, cx| {
            m.act(cx, |p| p.toggle_picked_table(session, &schema, &table));
        });
        true
    }

    /// Enter on a row that does not unfold.
    fn enter(&mut self, cx: &mut Context<Self>) -> bool {
        let id = self.tree.read(cx).selected_item().map(|i| i.id.clone());
        let Some(id) = id else { return false };
        // A table opens on Enter; Right unfolds it.
        let leaf = self
            .rows
            .borrow()
            .get(&id)
            .is_some_and(|i| !i.expandable || matches!(i.kind, ExplorerKind::Table { .. }));
        if leaf {
            self.activate(&id, cx);
        }
        leaf
    }
}

/// The entries of a row's menu, as the presenter gives them.
fn menu_of(model: &Entity<Model>, key: &ExplorerKey, mut menu: PopupMenu, cx: &App) -> PopupMenu {
    for entry in model.read(cx).presenter().explorer_menu(key) {
        let Some(command) = entry.command else {
            menu = menu.item(PopupMenuItem::label(entry.label));
            continue;
        };
        let model = model.clone();
        menu = menu.item(
            PopupMenuItem::new(entry.label)
                .disabled(!entry.enabled)
                .on_click(move |_, _, cx| {
                    let command = command.clone();
                    model.update(cx, |m, cx| m.act(cx, |p| p.run_explorer(command)));
                }),
        );
    }
    menu
}

fn row(
    ix: usize,
    item: &ExplorerItem,
    depth: usize,
    open: bool,
    model: &Entity<Model>,
    this: &Entity<Explorer>,
    cx: &App,
) -> ListItem {
    let p = palette(cx);
    let id = id_of(&item.key);
    let mut line = div()
        .id(("explorer-row", ix))
        .flex()
        .items_center()
        .gap_1p5()
        // The tree draws only the rows in view, which needs them all as high as each other.
        .h(px(26.))
        .w_full()
        .min_w_0()
        .pl(px(depth as f32 * 14.));
    let chevron = div().w(px(14.)).flex_shrink_0().when(item.expandable, |d| {
        d.child(
            Icon::new(if open {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .xsmall()
            .text_color(p.text_muted),
        )
    });
    // A table's arrow is told apart from its name, which opens it. The click is the tree's.
    line = match &item.kind {
        ExplorerKind::Table { .. } if item.expandable => line.child(
            chevron
                .id(("explorer-arrow", ix))
                .role(Role::Button)
                .aria_label(format!("Columns of {}", item.label))
                .aria_expanded(open)
                .test_support(),
        ),
        _ => line.child(chevron),
    };

    let text = |label: &str| div().truncate().child(label.to_owned());
    let small = |label: &str| {
        div()
            .flex_shrink_0()
            .text_size(px(11.))
            .text_color(p.text_muted)
            .child(label.to_owned())
    };
    let has_menu = matches!(
        item.kind,
        ExplorerKind::Instance { .. }
            | ExplorerKind::Database {
                accessible: true,
                ..
            }
    );
    line = match &item.kind {
        ExplorerKind::Instance {
            connected,
            connecting,
        } => {
            let color = if *connected { p.success } else { p.text_faint };
            line.child(icon("database").text_color(color))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .overflow_hidden()
                        .child(
                            div()
                                .flex_shrink_0()
                                .font_semibold()
                                .child(item.label.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(11.))
                                .text_color(p.text_muted)
                                .child(item.detail.clone().unwrap_or_default()),
                        ),
                )
                .when(*connecting, |d| d.child(Spinner::new().small()))
        }
        ExplorerKind::Database {
            current,
            system,
            accessible,
        } => {
            let color = if *accessible && !*system {
                p.text
            } else {
                p.text_muted
            };
            line.child(icon("database").small().text_color(p.text_muted))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .gap_1p5()
                        .items_center()
                        .child(
                            text(&item.label)
                                .text_color(color)
                                .when(*current, |d| d.font_bold()),
                        )
                        .when_some(item.detail.as_deref(), |d, detail| d.child(small(detail))),
                )
        }
        ExplorerKind::Schema => line
            .child(icon("folder").small().text_color(p.text_muted))
            .child(text(&item.label).flex_1()),
        ExplorerKind::Group { count } => line
            .child(text(&item.label).flex_1().text_color(p.text_muted))
            .child(small(&count.to_string()).pr_1()),
        ExplorerKind::Table {
            view,
            selected,
            picked,
        } => {
            let mark = if *picked {
                Icon::new(IconName::Check).text_color(p.accent_text)
            } else {
                icon(if *view { "eye" } else { "table" }).text_color(p.text_muted)
            };
            let (this, id) = (this.clone(), id.clone());
            // The name's own click: the arrow beside it is left to the tree, which unfolds.
            line.child(
                div()
                    .id(("explorer-table", ix))
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(mark.small())
                    .child(
                        text(&item.label)
                            .flex_1()
                            .when(*selected || *picked, |d| {
                                d.text_color(p.accent_text).font_semibold()
                            }),
                    )
                    .on_click(move |event, _, cx| {
                        cx.stop_propagation();
                        let pick = keys::command(&event.modifiers());
                        this.update(cx, |explorer, cx| explorer.click_table(&id, pick, cx));
                    }),
            )
        }
        ExplorerKind::Column { primary } => line
            .pl(px(depth as f32 * 14.))
            .child(
                div()
                    .w(px(18.))
                    .flex_shrink_0()
                    .text_size(px(theme::TINY))
                    .font_bold()
                    .text_color(p.accent_text)
                    .when(*primary, |d| d.child("PK")),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .max_w(px(160.))
                    .truncate()
                    .child(item.label.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(theme::SMALL))
                    .text_color(p.text_muted)
                    .child(item.detail.clone().unwrap_or_default()),
            ),
        ExplorerKind::Loading => line
            .child(Spinner::new().small())
            .child(text(&item.label).text_color(p.text_muted)),
        // One line, as every row; the whole text is in the tooltip and read out.
        ExplorerKind::Note { error } => line.child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.))
                .text_color(if *error { p.danger } else { p.text_muted })
                .child(item.label.clone()),
        ),
        ExplorerKind::Link => line.child(text(&item.label).text_color(p.accent_text)),
    };

    if has_menu {
        let model = model.clone();
        let key = item.key.clone();
        line = line.child(
            // The button's click must not also fold the row.
            div()
                .id(("explorer-menu-holder", ix))
                .flex_shrink_0()
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(
                    Button::new(("explorer-menu", ix))
                        .ghost()
                        .xsmall()
                        .compact()
                        .icon(IconName::Ellipsis)
                        .accessibility_label(format!("Actions for {}", item.label))
                        .dropdown_menu(move |menu, _, cx| menu_of(&model, &key, menu, cx)),
                ),
        );
    }
    if let ExplorerKey::Table(session, schema, table) = &item.key {
        let (model, session, schema, table) =
            (model.clone(), *session, schema.clone(), table.clone());
        line = line.tooltip(move |window, cx| {
            let columns: Vec<String> = model
                .read(cx)
                .presenter()
                .table_columns(session, &schema, &table)
                .iter()
                .map(client_core::presenter::ColumnRow::spoken)
                .collect();
            let title = table.clone();
            Tooltip::element(move |_, _| {
                div()
                    .child(div().font_semibold().child(title.clone()))
                    .children(columns.iter().take(40).cloned().map(|c| div().child(c)))
                    .when(columns.len() > 40, |d| {
                        d.child(format!("and {} more", columns.len() - 40))
                    })
            })
            .build(window, cx)
        });
    }
    if matches!(item.kind, ExplorerKind::Note { .. }) {
        let message = item.label.clone();
        line = line.tooltip(move |window, cx| Tooltip::new(message.clone()).build(window, cx));
    }
    if !item.expandable && !matches!(item.kind, ExplorerKind::Table { .. }) {
        let this = this.clone();
        line = line.on_click(move |_, _, cx| {
            this.update(cx, |explorer, cx| explorer.activate(&id, cx));
        });
    }
    ListItem::new(("explorer-item", ix))
        .py_0()
        .px_1()
        .rounded(px(6.))
        .child(line)
}

impl Render for Explorer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (rows, model, this) = (self.rows.clone(), self.model.clone(), cx.entity());
        let (menu_rows, menu_model) = (self.rows.clone(), self.model.clone());
        let tree = Tree::new(&self.tree, move |ix, entry, _, _, cx| {
            let item = rows.borrow().get(&entry.item().id).cloned();
            match item {
                Some(item) => row(
                    ix,
                    &item,
                    entry.depth(),
                    entry.is_expanded(),
                    &model,
                    &this,
                    cx,
                ),
                None => ListItem::new(("explorer-item", ix)),
            }
        })
        .context_menu(move |_, entry, menu, _, cx| {
            let key = menu_rows
                .borrow()
                .get(&entry.item().id)
                .map(|i| i.key.clone());
            match key {
                Some(key) => menu_of(&menu_model, &key, menu, cx),
                None => menu,
            }
        });
        div()
            .id("explorer-tree")
            .role(Role::Tree)
            .aria_label("Database instances")
            .size_full()
            .capture_key_down(cx.listener(|this, event: &gpui_kit::KeyDownEvent, _, cx| {
                let m = &event.keystroke.modifiers;
                let id = this.tree.read(cx).selected_item().map(|i| i.id.clone());
                if event.keystroke.key == "space"
                    && m.shift
                    && !(m.control || m.alt || m.platform)
                    && id.is_some_and(|id| this.toggle_picked(&id, cx))
                {
                    cx.stop_propagation();
                    return;
                }
                if event.keystroke.key == "enter"
                    && !event.keystroke.modifiers.modified()
                    && this.enter(cx)
                {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &Confirm, _, cx| {
                if this.enter(cx) {
                    cx.stop_propagation();
                }
            }))
            .child(tree)
    }
}
