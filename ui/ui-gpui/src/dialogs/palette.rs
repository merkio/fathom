//! The command palette: a search box over the presenter's list of commands, tables and saved
//! queries.

use client_core::presenter::{PaletteItem, Presenter};
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::input::{Enter, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Entity, IntoElement, Render, Role, ScrollHandle, Subscription,
    TestSupportExt as _, Window, div, px,
};

use super::Built;
use crate::model::{Changed, Model};
use crate::theme::palette;
use crate::widgets::{muted, section_label};

struct Search {
    model: Entity<Model>,
    query: Entity<InputState>,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl Search {
    fn tell(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Presenter)) {
        self.model.update(cx, |m, cx| m.act(cx, f));
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.tell(cx, |p| p.palette_move(delta));
        // Keeps the highlighted row in sight: the headings are children of the list too.
        let p = self.model.read(cx).presenter();
        let selected = p.palette.as_ref().map_or(0, |s| s.selected);
        let items = p.palette_items();
        let mut sections = 0;
        let mut last = "";
        for item in items.iter().take(selected + 1) {
            if item.section != last {
                last = item.section;
                sections += 1;
            }
        }
        self.scroll.scroll_to_item(selected + sections);
    }

    fn row(
        &self,
        ix: usize,
        item: &PaletteItem,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let p = palette(cx);
        let mut spoken = item.title.clone();
        if !item.subtitle.is_empty() {
            spoken = format!("{spoken}, {}", item.subtitle);
        }
        if let Some(on) = item.toggle {
            spoken = format!("{spoken}, {}", if on { "On" } else { "Off" });
        }
        let action = item.action.clone();
        div()
            .id(("palette-item", ix))
            .role(Role::ListBoxOption)
            .aria_label(spoken)
            .aria_selected(selected)
            .test_support()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .px_2()
            .py_1()
            .rounded(px(6.))
            .cursor_pointer()
            .hover(|d| d.bg(p.surface))
            .when(selected, |d| d.bg(p.accent_soft))
            .child(
                div()
                    .min_w_0()
                    .child(
                        div()
                            .when(selected, |d| d.text_color(p.accent_text).font_semibold())
                            .child(item.title.clone()),
                    )
                    .when(!item.subtitle.is_empty(), |d| {
                        d.child(
                            div()
                                .truncate()
                                .text_size(px(11.))
                                .text_color(p.text_muted)
                                .child(item.subtitle.clone()),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_3()
                    .children(
                        item.shortcut
                            .clone()
                            .map(|s| div().text_size(px(11.)).text_color(p.text_muted).child(s)),
                    )
                    .children(item.toggle.map(|on| {
                        div()
                            .font_bold()
                            .text_color(if on { p.success } else { p.text_faint })
                            .child(if on { "On" } else { "Off" })
                    })),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                let action = action.clone();
                this.tell(cx, |p| p.run_palette(action));
            }))
            .into_any_element()
    }
}

impl Render for Search {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let presenter = self.model.read(cx).presenter();
        let items = presenter.palette_items();
        let selected = presenter.palette.as_ref().map_or(0, |s| s.selected);
        let mut list = Vec::new();
        let mut section = "";
        for (ix, item) in items.iter().enumerate() {
            if item.section != section {
                section = item.section;
                list.push(section_label(section, cx).px_2().pt_2().into_any_element());
            }
            list.push(self.row(ix, item, ix == selected, cx));
        }
        div()
            .flex()
            .flex_col()
            .gap_1()
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.step(-1, cx)))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.step(1, cx)))
            .capture_action(cx.listener(|this, _: &Enter, _, cx| {
                cx.stop_propagation();
                this.tell(cx, Presenter::palette_accept);
            }))
            .child(Input::new(&self.query).aria_label("Search commands, tables, or settings"))
            .child(
                div()
                    .id("palette-list")
                    .role(Role::ListBox)
                    .aria_label("Commands")
                    .test_support()
                    .h(px(400.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .when(items.is_empty(), |d| {
                        d.child(muted("No matching commands", cx).p_2())
                    })
                    .children(list),
            )
            .child(
                muted(
                    "Up/Down navigate \u{00B7} Enter select \u{00B7} Esc close",
                    cx,
                )
                .text_size(px(11.)),
            )
    }
}

pub(super) fn build(model: Entity<Model>, window: &mut Window, cx: &mut App) -> Built {
    let query = cx.new(|cx| {
        InputState::new(window, cx).placeholder("Search commands, tables, or settings...")
    });
    let view = cx.new(|cx| {
        let subscriptions = vec![
            cx.subscribe(
                &query,
                |this: &mut Search, query, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        let text = query.read(cx).value().to_string();
                        this.scroll.scroll_to_item(0);
                        this.tell(cx, |p| p.set_palette_query(text));
                    }
                },
            ),
            cx.subscribe(&model, |_, _, _: &Changed, cx| cx.notify()),
        ];
        Search {
            model,
            query: query.clone(),
            scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    });
    window.defer(cx, move |window, cx| {
        query.update(cx, |s, cx| s.focus(window, cx));
    });
    Built {
        view: view.into(),
        width: px(640.),
        title: "Command palette".into(),
        confirm: None,
    }
}
