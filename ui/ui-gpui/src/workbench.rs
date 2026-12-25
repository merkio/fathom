//! The window: header, resizable panels, status bar, and what belongs to the window as a whole
//! (dialogs, shortcuts, theme, title, notifications and its place on the screen).

use std::time::{Duration, UNIX_EPOCH};

use application::usecases::{ThemePreference, WindowLayout};
use client_core::keymap::Action;
use client_core::presenter::{Dialog, Presenter, RightPanel, Status};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogId;
use gpui_kit::component::input::EditorState;
use gpui_kit::component::menu::{AppMenuBar, DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::resizable::{ResizableState, h_resizable, resizable_panel, v_resizable};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Sizable as _, StyledExt as _, TitleBar, WindowExt as _};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyView, App, Context, Decorations, Entity, FocusHandle, IntoElement, Keystroke, Render, Role,
    StyleRefinement, Subscription, Task, TestSupportExt as _, Window, div, px, relative,
};

use crate::ai::{AiBar, AiPanel};
use crate::editor::EditorPane;
use crate::model::Model;
use crate::results::Results;
use crate::sidebar::Sidebar;
use crate::tabs::Tabs;
use crate::theme::{self, palette};
use crate::widgets::{icon, muted, said, section_label};
use crate::{SaveLayout, dialogs, keys, menus, start};

const EXPLORER_WIDTH: f32 = 260.;
const SIDE_WIDTH: f32 = 320.;
/// How long the window must rest before its place is written.
const LAYOUT_DELAY: Duration = Duration::from_millis(500);

pub struct Workbench {
    model: Entity<Model>,
    sidebar: Entity<Sidebar>,
    tabs: Entity<Tabs>,
    editor: Entity<EditorPane>,
    results: Entity<Results>,
    ai_panel: Entity<AiPanel>,
    ai_bar: Entity<AiBar>,
    menu_bar: Option<Entity<AppMenuBar>>,
    columns: Entity<ResizableState>,
    rows: Entity<ResizableState>,
    focus: FocusHandle,
    /// The dialogs on screen, bottom first.
    open_dialogs: Vec<(Dialog, DialogId)>,
    layout: WindowLayout,
    save_layout: SaveLayout,
    saving: Option<Task<()>>,
    dark: Option<bool>,
    title: String,
    /// The error last announced, so that it is announced once.
    announced: Option<String>,
    selected_tab: Option<client_core::TabId>,
    _subscriptions: Vec<Subscription>,
}

fn presenter_has_tab(model: &Entity<Model>, cx: &App) -> bool {
    model.read(cx).presenter().selected.is_some()
}

fn act(model: &Entity<Model>, cx: &mut App, f: impl FnOnce(&mut Presenter)) {
    model.update(cx, |m, cx| m.act(cx, f));
}

/// Binds the menu's actions, which may come from the platform's menu bar whatever has the
/// keyboard.
fn menu_actions(model: &Entity<Model>, cx: &mut App) {
    macro_rules! on {
        ($($action:ident => $f:expr),* $(,)?) => {
            $({
                let model = model.downgrade();
                cx.on_action(move |_: &menus::$action, cx| {
                    if let Some(model) = model.upgrade() {
                        // Deferred: the action may arrive while a view is being updated.
                        cx.defer(move |cx| act(&model, cx, $f));
                    }
                });
            })*
        };
    }
    on!(
        NewQuery => |p| { p.new_query(); },
        NewConnection => |p| p.new_connection_form(),
        ManageInstances => |p| p.open_instances(None),
        SaveQuery => |p| p.perform(Action::SaveQuery),
        SaveQueryAs => |p| p.open_save_dialog(true),
        CancelQuery => |p| { if let Some(tab) = p.selected { p.cancel(tab) } },
        RunQuery => |p| p.perform(Action::RunQuery),
        ReviewChanges => |p| p.perform(Action::ReviewChanges),
        CommandPalette => |p| p.perform(Action::CommandPalette),
        ToggleExplorer => |p| p.perform(Action::ToggleExplorer),
        ToggleResults => |p| p.perform(Action::ToggleResults),
        ToggleHistory => |p| p.perform(Action::ToggleSidePanel),
        FocusMode => |p| p.perform(Action::FocusMode),
        ResetLayout => |p| p.perform(Action::ResetLayout),
        ThemeLight => |p| p.set_theme(ThemePreference::Light),
        ThemeDark => |p| p.set_theme(ThemePreference::Dark),
        ThemeSystem => |p| p.set_theme(ThemePreference::System),
        KeyboardShortcuts => |p| p.shortcuts_dialog = true,
        Settings => |p| p.settings_open = true,
        AiAssistant => Presenter::open_ai_panel,
        ExportResults => |p| p.perform(Action::ExportData),
        SaveScript => Presenter::open_save_script,
        OpenScript => Presenter::open_script_browser,
        StorageConnections => Presenter::open_storage_dialog,
        BackupDatabases => |p| p.open_backup_dialog(None, None),
        RestoreBackup => |p| p.open_restore_dialog(None, None),
        BackupHistory => Presenter::open_backup_history,
        Jobs => |p| p.jobs_open = true,
    );
}

impl Workbench {
    pub(crate) fn new(
        model: Entity<Model>,
        layout: WindowLayout,
        save_layout: SaveLayout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let sidebar = cx.new(|cx| Sidebar::new(model.clone(), window, cx));
        let tabs = cx.new(|cx| Tabs::new(model.clone(), cx));
        let editor = cx.new(|cx| EditorPane::new(model.clone(), window, cx));
        let results = cx.new(|cx| Results::new(model.clone(), window, cx));
        let ai_panel = cx.new(|cx| AiPanel::new(model.clone(), window, cx));
        let ai_bar = cx.new(|cx| AiBar::new(model.clone(), window, cx));
        let keymap = model.read(cx).presenter().keymap.clone();
        menus::bind(&keymap, cx);
        menus::install(cx);
        menu_actions(&model, cx);
        let menu_bar = (!cfg!(target_os = "macos")).then(|| AppMenuBar::new(cx));

        let this = cx.entity().downgrade();
        let handle = window.window_handle();
        let subscriptions = vec![
            cx.intercept_keystrokes(move |event, window, cx| {
                if window.window_handle() == handle {
                    let _ = this.update(cx, |this, cx| {
                        this.keystroke(&event.keystroke, window, cx);
                    });
                }
            }),
            cx.observe_in(&model, window, |this, _, window, cx| {
                this.follow(window, cx);
                cx.notify();
            }),
            cx.observe_window_appearance(window, |this, window, cx| {
                this.follow(window, cx);
                cx.notify();
            }),
            cx.observe_window_bounds(window, |this, window, cx| this.moved(window, cx)),
            // What was moved or resized within the last moment.
            cx.on_app_quit(|this, _| {
                this.flush_layout();
                async {}
            }),
            cx.on_release(|this, _| this.flush_layout()),
        ];
        let mut this = Self {
            model,
            sidebar,
            tabs,
            editor,
            results,
            ai_panel,
            ai_bar,
            menu_bar,
            columns: cx.new(|_| ResizableState::default()),
            rows: cx.new(|_| ResizableState::default()),
            focus: cx.focus_handle(),
            open_dialogs: Vec::new(),
            layout,
            save_layout,
            saving: None,
            dark: None,
            title: String::new(),
            announced: None,
            selected_tab: None,
            _subscriptions: subscriptions,
        };
        this.focus.focus(window, cx);
        this.follow(window, cx);
        this
    }

    pub fn model(&self) -> &Entity<Model> {
        &self.model
    }

    /// The selected tab's editor, where the platform's input method writes.
    pub fn editor_state(&self, cx: &App) -> Option<Entity<EditorState>> {
        self.editor.read(cx).state(cx).map(|(_, state)| state)
    }

    /// F6 and Shift+F6 take the keyboard from the explorer to the editor to the results and
    /// round, which Tab cannot do: in the editor it indents.
    fn next_pane(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let presenter = self.model.read(cx).presenter();
        let (explorer_shown, results_shown) = (presenter.prefs.explorer, presenter.prefs.results);
        let explorer = self.sidebar.read(cx).explorer();
        let at = if explorer.read(cx).is_focused(window, cx) {
            0
        } else if self.editor.read(cx).is_focused(window, cx) {
            1
        } else {
            2
        };
        let step = if back { 2 } else { 1 };
        // The next pane that is there to take it.
        for turn in 1..=3 {
            let taken = match (at + turn * step) % 3 {
                0 => explorer_shown && explorer.update(cx, |e, cx| e.focus(window, cx)),
                1 => {
                    let open = presenter_has_tab(&self.model, cx);
                    if open {
                        self.editor.update(cx, |e, cx| e.focus(window, cx));
                    }
                    open
                }
                _ => results_shown && self.results.update(cx, |r, cx| r.focus(window, cx)),
            };
            if taken {
                break;
            }
        }
    }

    /// A keystroke, before any widget sees it: the configured shortcuts work wherever the
    /// keyboard is.
    fn keystroke(&mut self, k: &Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        let presenter = self.model.read(cx).presenter();
        // Bare keys act only where no text is typed: the grid takes them itself.
        let Some(action) = keys::action_for(&presenter.keymap, k, |a| {
            presenter.offers(a) && !a.allows_bare_key()
        }) else {
            let m = &k.modifiers;
            if k.key == "f6"
                && !(m.control || m.alt || m.platform)
                && presenter.dialogs().is_empty()
            {
                self.next_pane(m.shift, window, cx);
                cx.stop_propagation();
            }
            return;
        };
        match action {
            Action::Autocomplete => {
                if !self.editor.read(cx).is_focused(window, cx) {
                    return;
                }
                self.editor.update(cx, EditorPane::request_popup);
            }
            // The bar under the editor, or the panel where it is not asking.
            Action::AskAi => {
                if !presenter.dialogs().is_empty() || presenter.selected.is_none() {
                    return;
                }
                if !self.ai_bar.update(cx, |bar, cx| bar.focus(window, cx)) {
                    act(&self.model, cx, Presenter::open_ai_panel);
                }
            }
            // Every dialog is in front of the editor here, the lists that only report too.
            Action::RunQuery if presenter.top_dialog().is_some() => {}
            _ => act(&self.model, cx, |p| p.perform(action)),
        }
        cx.stop_propagation();
    }

    /// Brings the window in line with the presenter: theme, title, dialogs, announcements.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let presenter = self.model.read(cx).presenter();
        let dark = theme::is_dark(presenter.prefs.theme, window.appearance());
        let title = presenter
            .breadcrumb()
            .map_or_else(|| "Fathom".to_owned(), |b| format!("Fathom \u{2014} {b}"));
        let error = match &presenter.status {
            Some(Status::Error(m)) => Some(m.clone()),
            _ => None,
        };
        let selected = presenter.selected;
        let dialogs = presenter.dialogs();
        if self.dark != Some(dark) {
            self.dark = Some(dark);
            theme::apply(dark, cx);
        }
        if self.title != title {
            window.set_window_title(&title);
            self.title = title;
        }
        if self.announced != error {
            if let Some(message) = &error {
                window.push_notification(Notification::error(message.clone()), cx);
            }
            self.announced = error;
        }
        let new_tab = self.selected_tab != selected;
        self.selected_tab = selected;
        self.reconcile(&dialogs, window, cx);
        // A tab the user went to has the keyboard.
        if new_tab && dialogs.is_empty() {
            let editor = self.editor.clone();
            window.defer(cx, move |window, cx| {
                editor.update(cx, |e, cx| e.focus(window, cx));
            });
        }
    }

    /// Opens and closes dialogs until those on screen are the presenter's.
    fn reconcile(&mut self, wanted: &[Dialog], window: &mut Window, cx: &mut Context<Self>) {
        let same = self
            .open_dialogs
            .iter()
            .zip(wanted)
            .take_while(|((d, _), w)| d == *w)
            .count();
        while self.open_dialogs.len() > same {
            if let Some((_, id)) = self.open_dialogs.pop() {
                window.close_dialog_by_id(id, cx);
            }
        }
        for dialog in &wanted[same..] {
            let id = self.open_dialog(*dialog, window, cx);
            self.open_dialogs.push((*dialog, id));
        }
    }

    fn open_dialog(&self, dialog: Dialog, window: &mut Window, cx: &mut Context<Self>) -> DialogId {
        let built = dialogs::build(dialog, &self.model, window, cx);
        let model = self.model.clone();
        window.open_dialog(cx, move |surface, window, _| {
            let (cancel, ok) = (model.clone(), model.clone());
            let confirm = built.confirm;
            let surface = surface
                .title(built.title.clone())
                .w(built.width)
                .close_button(false)
                .overlay_closable(dialog == Dialog::Palette);
            let surface = if dialog == Dialog::Palette {
                surface.margin_top(px(90.))
            } else {
                surface.centered()
            };
            surface
                // The presenter closes its dialogs; the surface follows it.
                .on_cancel(move |_, _, cx| {
                    act(&cancel, cx, |p| p.close_dialog(dialog));
                    false
                })
                .on_ok(move |_, _, cx| {
                    if let Some(confirm) = confirm {
                        act(&ok, cx, confirm);
                    }
                    false
                })
                .child(
                    div()
                        .id("dialog-body")
                        .text_size(px(theme::BODY))
                        .max_h(window.viewport_size().height - px(110.))
                        .overflow_y_scroll()
                        .child(built.view.clone()),
                )
        })
    }

    /// The window was moved or resized.
    fn moved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let bounds = window.window_bounds();
        let maximized = matches!(bounds, gpui_kit::WindowBounds::Maximized(_));
        let restored = bounds.get_bounds();
        self.layout.x = Some(f32::from(restored.origin.x));
        self.layout.y = Some(f32::from(restored.origin.y));
        self.layout.width = Some(f32::from(restored.size.width));
        self.layout.height = Some(f32::from(restored.size.height));
        self.layout.maximized = maximized;
        self.save_later(cx);
    }

    fn resized(&mut self, cx: &mut Context<Self>) {
        let columns = self.columns.read(cx).sizes().clone();
        let rows = self.rows.read(cx).sizes().clone();
        let prefs = self.model.read(cx).presenter().prefs;
        let size = |sizes: &[gpui_kit::Pixels], ix: usize| sizes.get(ix).map(|s| f32::from(*s));
        if prefs.explorer {
            self.layout.explorer_width = size(&columns, 0);
        }
        if prefs.side_panel {
            self.layout.side_panel_width = size(&columns, 2);
        }
        if prefs.results {
            self.layout.results_height = size(&rows, 1);
        }
        self.save_later(cx);
    }

    /// Writes the layout if a change to it is still waiting.
    fn flush_layout(&mut self) {
        if self.saving.take().is_some() {
            (self.save_layout)(&self.layout);
        }
    }

    fn save_later(&mut self, cx: &mut Context<Self>) {
        let timer = cx.background_executor().timer(LAYOUT_DELAY);
        self.saving = Some(cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |this, _| this.flush_layout());
        }));
    }

    /// "2 running", or "Jobs" once they ended; nothing before the first job.
    fn jobs_indicator(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let p = palette(cx);
        let presenter = self.model.read(cx).presenter();
        if presenter.jobs.is_empty() {
            return None;
        }
        let active = presenter.active_jobs();
        let text = if active == 0 {
            "Jobs".to_owned()
        } else {
            format!("{active} running")
        };
        Some(
            div()
                .flex()
                .items_center()
                .gap_1()
                .when(active > 0, |d| d.child(Spinner::new().small()))
                .child(
                    Button::new("jobs")
                        .ghost()
                        .small()
                        .text_color(if active > 0 {
                            p.accent_text
                        } else {
                            p.text_muted
                        })
                        .label(text.clone())
                        .accessibility_label(text)
                        .tooltip("Running and finished exports, backups and restores")
                        .on_click(cx.listener(|this, _, _, cx| {
                            act(&this.model, cx, |p| p.jobs_open = true);
                        })),
                ),
        )
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let presenter = self.model.read(cx).presenter();
        let crumb = presenter.breadcrumb();
        let search_key = presenter
            .keymap
            .hint(Action::CommandPalette)
            .unwrap_or_default();
        let reset_key = presenter
            .keymap
            .hint(Action::ResetLayout)
            .unwrap_or_default();
        let theme_hint = presenter.theme_hint();
        let theme_icon = match presenter.prefs.theme {
            ThemePreference::System => "sun-moon",
            ThemePreference::Light => "sun",
            ThemePreference::Dark => "moon",
        };
        let model = self.model.clone();
        let layout = Button::new("layout-menu")
            .ghost()
            .small()
            .accessibility_label("Layout")
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon("layout-dashboard").small())
                    .child("Layout")
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(p.text_muted)
                            .child(reset_key),
                    ),
            )
            .dropdown_menu(move |mut menu, _, cx: &mut Context<_>| {
                let prefs = model.read(cx).presenter().prefs;
                let item = |label: &'static str, on: bool, f: fn(&mut Presenter)| {
                    let model = model.clone();
                    PopupMenuItem::new(label)
                        .checked(on)
                        .on_click(move |_, _, cx| act(&model, cx, f))
                };
                menu = menu
                    .item(item("Explorer", prefs.explorer, Presenter::toggle_explorer))
                    .item(item(
                        "Results panel",
                        prefs.results,
                        Presenter::toggle_results,
                    ))
                    .item(item(
                        "Query history",
                        prefs.side_panel,
                        Presenter::toggle_side_panel,
                    ))
                    .separator()
                    .item(item(
                        "Table aliases in completion",
                        prefs.table_aliases,
                        Presenter::toggle_table_aliases,
                    ))
                    .item(item(
                        "Underline unknown names",
                        prefs.diagnostics,
                        Presenter::toggle_diagnostics,
                    ))
                    .separator();
                let model = model.clone();
                menu.item(
                    PopupMenuItem::new("Reset layout")
                        .on_click(move |_, _, cx| act(&model, cx, Presenter::reset_layout)),
                )
            });
        div()
            .id("header")
            .role(Role::Banner)
            .test_support()
            .flex()
            .items_center()
            .gap_3()
            .h(px(44.))
            .flex_shrink_0()
            .px_3()
            .bg(p.chrome)
            .border_b_1()
            .border_color(p.border)
            .child(div().font_bold().child("Fathom"))
            .children(self.menu_bar.clone())
            .child(
                div().flex_1().min_w_0().flex().justify_center().children(
                    crumb.map(|c| said("breadcrumb", c).truncate().text_color(p.text_muted)),
                ),
            )
            .children(self.jobs_indicator(cx))
            .child(layout)
            .child(
                Button::new("settings")
                    .ghost()
                    .small()
                    .icon(gpui_kit::component::IconName::Settings)
                    .accessibility_label("Settings")
                    .tooltip("Settings")
                    .on_click(cx.listener(|this, _, _, cx| {
                        act(&this.model, cx, |p| p.settings_open = true);
                    })),
            )
            .child(
                Button::new("theme")
                    .ghost()
                    .small()
                    .icon(icon(theme_icon))
                    .accessibility_label(theme_hint)
                    .tooltip(theme_hint)
                    .on_click(cx.listener(|this, _, _, cx| {
                        act(&this.model, cx, Presenter::cycle_theme);
                    })),
            )
            .child(
                Button::new("open-palette")
                    .outline()
                    .small()
                    .accessibility_label("Search commands, tables and queries")
                    .tooltip("Search commands, tables and queries")
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_color(p.text_muted)
                            .child(icon("search").xsmall())
                            .child(search_key),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        act(&this.model, cx, Presenter::open_palette);
                    })),
            )
    }

    fn history(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let p = palette(cx);
        let presenter = self.model.read(cx).presenter();
        let entries = presenter.history.iter().enumerate().map(|(ix, entry)| {
            let first = entry.text.lines().next().unwrap_or_default().to_owned();
            let secs = entry
                .executed_at
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let detail = format!(
                "{}\n\n{} ms, finished at unix time {secs}",
                entry.text,
                entry.elapsed.as_millis()
            );
            let spoken = if entry.succeeded {
                first.clone()
            } else {
                format!("{first}, failed")
            };
            Button::new(("history", ix))
                .ghost()
                .small()
                .w_full()
                .justify_start()
                .accessibility_label(spoken)
                .child(
                    div()
                        .id(("history-text", ix))
                        .w_full()
                        .truncate()
                        .when(!entry.succeeded, |d| d.text_color(p.danger))
                        .child(first)
                        .tooltip(move |window, cx| Tooltip::new(detail.clone()).build(window, cx)),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    act(&this.model, cx, |p| p.use_history(ix));
                }))
        });
        let entries: Vec<_> = entries.collect();
        div()
            .id("history")
            .role(Role::Region)
            .aria_label("Query history")
            .test_support()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .child(section_label("Query history", cx))
            .child(
                div()
                    .id("history-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .when(entries.is_empty(), |d| d.child(muted("No queries yet", cx)))
                    .children(entries),
            )
            .into_any_element()
    }

    /// The column at the right: the query history, or the AI assistant.
    fn side_panel(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let shown = self.model.read(cx).presenter().right_panel;
        let tab = |id: &'static str, label: &'static str, panel: RightPanel| {
            let on = shown == panel;
            div()
                .border_b_2()
                .border_color(if on {
                    p.accent
                } else {
                    gpui_kit::transparent_black()
                })
                .child(
                    Button::new(id)
                        .ghost()
                        .small()
                        .role(Role::Tab)
                        .aria_selected(on)
                        .label(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            act(&this.model, cx, |p| p.right_panel = panel);
                        })),
                )
        };
        let tabs = div()
            .flex()
            .flex_shrink_0()
            .gap_1()
            .border_b_1()
            .border_color(p.border)
            .child(tab("tab-history", "History", RightPanel::History))
            .child(tab("tab-ai", "AI assistant", RightPanel::Ai));
        let body = match shown {
            RightPanel::History => self.history(cx),
            RightPanel::Ai => div()
                .flex_1()
                .min_h_0()
                .child(self.ai_panel.clone())
                .into_any_element(),
        };
        div()
            .id("side-panel")
            .role(Role::Complementary)
            .aria_label("History and AI assistant")
            .test_support()
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .bg(p.surface)
            .child(tabs)
            .child(body)
    }

    fn status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let presenter = self.model.read(cx).presenter();
        let line = presenter.status_line();
        let status = presenter.status.clone();
        div()
            .id("status-bar")
            .role(Role::ContentInfo)
            .test_support()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .h(px(28.))
            .flex_shrink_0()
            .px_3()
            .bg(p.chrome)
            .border_t_1()
            .border_color(p.border)
            .text_size(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .min_w_0()
                    .when(line.connected, |d| {
                        d.child(
                            said("connection-state", "\u{2713} Connected").text_color(p.success),
                        )
                        .child(said("connection-place", line.place).text_color(p.text_muted))
                    })
                    .when(!line.connected, |d| {
                        d.child(said("connection-state", "Not connected").text_color(p.text_muted))
                    })
                    .children(status.map(|s| {
                        let (text, color) = match s {
                            Status::Info(m) => (m, p.text_muted),
                            Status::Error(m) => (m, p.danger),
                        };
                        said("status-message", text.replace('\n', " "))
                            .truncate()
                            .text_color(color)
                    })),
            )
            .children(line.cursor.map(|(row, column)| {
                div()
                    .flex()
                    .flex_shrink_0()
                    .gap_3()
                    .text_color(p.text_muted)
                    .children(line.engine.map(|e| said("engine", e)))
                    .child("UTF-8")
                    .child(said("cursor", format!("Ln {row}, Col {column}")))
            }))
    }

    fn center(&self, window: &Window, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        // With nothing open there is nothing to edit and no result: a start screen instead.
        if self.model.read(cx).presenter().selected.is_none() {
            return start::screen(&self.model, cx).into_any_element();
        }
        let results = self.model.read(cx).presenter().prefs.results;
        let height = self
            .layout
            .results_height
            .unwrap_or_else(|| (f32::from(window.viewport_size().height) * 0.45).max(260.));
        let this = cx.entity().downgrade();
        v_resizable("center")
            .with_state(&self.rows)
            .on_resize(move |_, _, cx| {
                let _ = this.update(cx, |this, cx| this.resized(cx));
            })
            .child(
                resizable_panel()
                    .size_range(px(140.)..gpui_kit::Pixels::MAX)
                    .child(
                        div()
                            .size_full()
                            .flex()
                            .flex_col()
                            .child(self.tabs.clone())
                            .child(
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .child(AnyView::from(self.editor.clone()).cached(full())),
                            )
                            .child(self.ai_bar.clone()),
                    ),
            )
            .child(
                resizable_panel()
                    .visible(results)
                    .size(px(height))
                    .size_range(px(120.)..gpui_kit::Pixels::MAX)
                    .child(AnyView::from(self.results.clone()).cached(full())),
            )
            .into_any_element()
    }
}

fn full() -> StyleRefinement {
    let mut style = StyleRefinement::default();
    style.size.width = Some(relative(1.).into());
    style.size.height = Some(relative(1.).into());
    style
}

impl Render for Workbench {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let prefs = self.model.read(cx).presenter().prefs;
        let this = cx.entity().downgrade();
        let explorer = self.layout.explorer_width.unwrap_or(EXPLORER_WIDTH);
        let side = self.layout.side_panel_width.unwrap_or(SIDE_WIDTH);
        let columns = h_resizable("columns")
            .with_state(&self.columns)
            .on_resize(move |_, _, cx| {
                let _ = this.update(cx, |this, cx| this.resized(cx));
            })
            .child(
                resizable_panel()
                    .visible(prefs.explorer)
                    .size(px(explorer))
                    .size_range(px(200.)..px(600.))
                    .fixed()
                    .child(AnyView::from(self.sidebar.clone()).cached(full())),
            )
            .child(
                resizable_panel()
                    .size_range(px(360.)..gpui_kit::Pixels::MAX)
                    .child(self.center(window, cx)),
            )
            .child(
                resizable_panel()
                    .visible(prefs.side_panel)
                    .size(px(side))
                    .size_range(px(220.)..px(700.))
                    .fixed()
                    .child(self.side_panel(cx)),
            );
        div()
            .id("workbench")
            .key_context("Fathom")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(p.bg)
            .text_color(p.text)
            .text_size(px(theme::BODY))
            // Where the window system draws no title bar (some Wayland desktops), the window
            // draws its own, with the buttons to minimise, maximise and close it.
            .when(
                matches!(window.window_decorations(), Decorations::Client { .. }),
                |d| d.child(TitleBar::new().child(self.title.clone())),
            )
            .child(self.header(cx))
            .child(div().flex_1().min_h_0().child(columns))
            .child(self.status_bar(cx))
    }
}
