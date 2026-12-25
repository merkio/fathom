//! Appearance, the editor and the AI in one place. The panels and the assistant offer the same
//! settings where they are used.

use application::usecases::ThemePreference;
use client_core::presenter::Presenter;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::Sizable as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Entity, IntoElement, Render, SharedString, Subscription, Window, div, px,
};

use super::{Built, footer, scrolling};
use crate::ai::{AiProvider, InlineSettings};
use crate::forms::{choices, tell, telling};
use crate::model::{Changed, Model};
use crate::theme::palette;
use crate::widgets::section_label;

struct Settings {
    model: Entity<Model>,
    provider: Entity<AiProvider>,
    inline: Entity<InlineSettings>,
    _subscription: Subscription,
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let prefs = self.model.read(cx).presenter().prefs;
        let switch = |id: &'static str, label: &'static str, on: bool, f: fn(&mut Presenter)| {
            let model = self.model.clone();
            Checkbox::new(id)
                .checked(on)
                .label(label)
                .accessibility_label(label)
                .on_change(move |_, _, cx| tell(&model, cx, f))
        };
        let section = || {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .pb_3()
                .border_b_1()
                .border_color(p.border)
        };
        let themes = [
            (ThemePreference::System, "Follow the system"),
            (ThemePreference::Light, "Light"),
            (ThemePreference::Dark, "Dark"),
        ]
        .map(|(t, label)| (t, SharedString::from(label), true));
        let body = scrolling("settings-body", window)
            .gap_3()
            .child(
                section()
                    .child(section_label("Appearance", cx))
                    .child(choices(
                        "theme-choice",
                        themes,
                        &prefs.theme,
                        &self.model,
                        |p, theme| p.set_theme(theme),
                    ))
                    .child(switch(
                        "set-explorer",
                        "Explorer",
                        prefs.explorer,
                        Presenter::toggle_explorer,
                    ))
                    .child(switch(
                        "set-results",
                        "Results panel",
                        prefs.results,
                        Presenter::toggle_results,
                    ))
                    .child(switch(
                        "set-side-panel",
                        "History and AI panel",
                        prefs.side_panel,
                        Presenter::toggle_side_panel,
                    ))
                    .child(switch(
                        "set-all-databases",
                        "List system databases and ones you may not open",
                        prefs.all_databases,
                        Presenter::toggle_all_databases,
                    )),
            )
            .child(
                section()
                    .child(section_label("Editor", cx))
                    .child(switch(
                        "set-aliases",
                        "Table aliases in completion",
                        prefs.table_aliases,
                        Presenter::toggle_table_aliases,
                    ))
                    .child(switch(
                        "set-diagnostics",
                        "Underline unknown names",
                        prefs.diagnostics,
                        Presenter::toggle_diagnostics,
                    )),
            )
            .child(
                section()
                    .child(section_label("AI assistant", cx))
                    .child(self.provider.clone()),
            )
            .child(
                section()
                    .child(section_label("Inline suggestions", cx))
                    .child(self.inline.clone()),
            );
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(body)
            .child(
                footer()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                Button::new("settings-shortcuts")
                                    .outline()
                                    .small()
                                    .label("Keyboard shortcuts...")
                                    .on_click(telling(&self.model, |p| p.shortcuts_dialog = true)),
                            )
                            .child(
                                Button::new("settings-storage")
                                    .outline()
                                    .small()
                                    .label("Storage connections...")
                                    .on_click(telling(&self.model, Presenter::open_storage_dialog)),
                            ),
                    )
                    .child(
                        Button::new("close-settings")
                            .primary()
                            .small()
                            .label("Done")
                            .on_click(telling(&self.model, |p| p.settings_open = false)),
                    ),
            )
    }
}

pub(super) fn build(model: Entity<Model>, window: &mut Window, cx: &mut App) -> Built {
    let view = cx.new(|cx| {
        let provider = cx.new(|cx| AiProvider::new(model.clone(), window, cx));
        let inline = cx.new(|cx| InlineSettings::new(model.clone(), cx));
        let subscription = cx.subscribe(&model, |_, _, _: &Changed, cx| cx.notify());
        Settings {
            model,
            provider,
            inline,
            _subscription: subscription,
        }
    });
    Built {
        view: view.into(),
        width: px(580.),
        title: "Settings".into(),
        confirm: None,
    }
}
