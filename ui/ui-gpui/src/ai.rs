//! The AI assistant: the panel (provider, model and key, the five tasks, the streamed reply and
//! the inline suggestion settings) and the one-line bar under the editor. SQL is never run from
//! here: the presenter only ever puts it into the editor, when asked.

use application::llm::StatementKind;
use application::usecases::AssistReply;
use client_core::ai::{
    AiMode, AiRunState, ModelsState, ROWS_WILL_BE_SENT, SHARE_ROWS, WHAT_IS_SENT, draft_summary,
    statement_label,
};
use client_core::inline::inline_warning;
use client_core::keymap::Action;
use client_core::presenter::Presenter;
use domain::{ModelId, ProviderId, Role as Speaker};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Disableable as _, IconName, Sizable as _, StyledExt as _};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Entity, Focusable as _, IntoElement, Render, Role,
    SharedString, Subscription, TestSupportExt as _, Window, div, px,
};

use crate::forms::{Bound, BoundArea, BoundSpec, choices, picker, tell, telling};
use crate::model::{Changed, Model};
use crate::theme::{self, palette};
use crate::widgets::{busy, muted, note, said};

fn watch<V: 'static>(model: &Entity<Model>, cx: &mut Context<V>) -> Subscription {
    cx.subscribe(model, |_, _, changed: &Changed, cx| {
        if *changed == Changed::All {
            cx.notify();
        }
    })
}

/// The provider and model pickers for one use of the AI.
#[allow(clippy::too_many_arguments)] // what one of the two uses of the pickers differs in
fn model_pickers(
    id: &'static str,
    what: &str,
    provider: Option<ProviderId>,
    model: Option<ModelId>,
    state: &Entity<Model>,
    cx: &App,
    pick_provider: fn(&mut Presenter, ProviderId),
    pick_model: fn(&mut Presenter, ModelId),
) -> gpui_kit::Div {
    let ai = &state.read(cx).presenter().ai;
    let providers: Vec<ProviderId> = ai.providers.iter().map(|p| p.id.clone()).collect();
    let options = providers
        .iter()
        .map(|id| (id.as_str().to_owned().into(), Some(id) == provider.as_ref()))
        .collect();
    let models = provider
        .as_ref()
        .and_then(|id| ai.provider(id))
        .map(|p| &p.models);
    let (model_ids, model_options, state_note): (Vec<ModelId>, Vec<(SharedString, bool)>, _) =
        match models {
            Some(ModelsState::Ready(models)) => (
                models.iter().map(|m| m.id.clone()).collect(),
                models
                    .iter()
                    .map(|m| (m.display_name.clone().into(), Some(&m.id) == model.as_ref()))
                    .collect(),
                None,
            ),
            Some(ModelsState::Loading) => (Vec::new(), Vec::new(), Some("Loading models...")),
            Some(ModelsState::Failed(_)) => (Vec::new(), Vec::new(), Some("No models")),
            _ => (Vec::new(), Vec::new(), None),
        };
    let shown_provider = provider
        .as_ref()
        .map_or_else(|| "Choose provider".to_owned(), |p| p.as_str().to_owned());
    let shown_model = model
        .as_ref()
        .map_or_else(|| "Choose model".to_owned(), |m| m.as_str().to_owned());
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(picker(
            (id, 0usize),
            &format!("{what} provider"),
            shown_provider,
            options,
            state,
            move |p, ix| {
                if let Some(id) = providers.get(ix) {
                    pick_provider(p, id.clone());
                }
            },
        ))
        .child(picker(
            (id, 1usize),
            &format!("{what} model"),
            shown_model,
            model_options,
            state,
            move |p, ix| {
                if let Some(id) = model_ids.get(ix) {
                    pick_model(p, id.clone());
                }
            },
        ))
        .children(state_note.map(|n| note(n, cx)))
}

/// Which provider and model the assistant uses, and the provider's API key.
pub(crate) struct AiProvider {
    model: Entity<Model>,
    key: Bound,
    _subscription: Subscription,
}

impl AiProvider {
    pub fn new(model: Entity<Model>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let typed = model.read(cx).presenter().ai.api_key_input.clone();
        let key = Bound::new(
            &model,
            BoundSpec::new(typed).secret().enter(Presenter::ai_save_key),
            |p, text| p.ai.api_key_input = text,
            window,
            cx,
        );
        let subscription = watch(&model, cx);
        Self {
            model,
            key,
            _subscription: subscription,
        }
    }
}

impl Render for AiProvider {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let typed = self.model.read(cx).presenter().ai.api_key_input.clone();
        self.key.sync(&typed, window, cx);
        let presenter = self.model.read(cx).presenter();
        if presenter.ai.providers.is_empty() {
            return div().child(muted("No AI providers are configured.", cx));
        }
        let settings = presenter.ai.settings.clone();
        let secrets = presenter.secrets_note();
        let selected = presenter.ai.selected_provider();
        let failed = selected.and_then(|s| match &s.models {
            ModelsState::Failed(e) => Some(e.clone()),
            _ => None,
        });
        let key = selected
            .filter(|s| s.needs_key)
            .map(|s| s.key_set == Some(true));
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(model_pickers(
                        "assistant",
                        "Assistant",
                        settings.provider,
                        settings.model,
                        &self.model,
                        cx,
                        Presenter::ai_select_provider,
                        Presenter::ai_select_model,
                    ))
                    .child(
                        Button::new("refresh-models")
                            .ghost()
                            .small()
                            .label("Refresh")
                            .tooltip("Reload the model list")
                            .on_click(telling(&self.model, Presenter::ai_refresh_models)),
                    ),
            )
            .children(failed.map(|e| {
                said("models-error", e)
                    .text_size(px(theme::SMALL))
                    .text_color(p.danger)
            }))
            .when_some(key, |d, set| {
                d.child(self.key.input("API key"))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                Button::new("save-key")
                                    .outline()
                                    .small()
                                    .label("Save key")
                                    .on_click(telling(&self.model, Presenter::ai_save_key)),
                            )
                            .when(set, |d| {
                                d.child(
                                    Button::new("remove-key")
                                        .outline()
                                        .small()
                                        .label("Remove")
                                        .accessibility_label("Remove the API key")
                                        .on_click(telling(&self.model, Presenter::ai_clear_key)),
                                )
                            }),
                    )
                    .child(note(
                        if set {
                            "An API key is saved; enter a new one to replace it."
                        } else {
                            "No API key yet."
                        },
                        cx,
                    ))
                    .children(secrets.map(|s| note(s, cx)))
            })
    }
}

/// The switch for suggestions while typing, with what it sends said beside it.
pub(crate) struct InlineSettings {
    model: Entity<Model>,
    _subscription: Subscription,
}

impl InlineSettings {
    pub fn new(model: Entity<Model>, cx: &mut Context<Self>) -> Self {
        let subscription = watch(&model, cx);
        Self {
            model,
            _subscription: subscription,
        }
    }
}

impl Render for InlineSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let presenter = self.model.read(cx).presenter();
        let settings = presenter.inline.settings.clone();
        let error = presenter.inline.error.clone();
        let warning = inline_warning(settings.provider.as_ref().map(ProviderId::as_str));
        let incomplete =
            settings.enabled && (settings.provider.is_none() || settings.model.is_none());
        let model = self.model.clone();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                Checkbox::new("inline-enabled")
                    .small()
                    .checked(settings.enabled)
                    .label("Suggest completions as I type (off by default)")
                    .accessibility_label("Suggest completions as I type (off by default)")
                    .on_change(move |on: &bool, _, cx| {
                        let on = *on;
                        tell(&model, cx, |p| p.inline_set_enabled(on));
                    }),
            )
            .child(
                said("inline-warning", warning)
                    .text_size(px(theme::SMALL))
                    .text_color(p.warning),
            )
            .child(note(
                "Tab accepts a suggestion. Each connection can override this in its settings.",
                cx,
            ))
            .child(model_pickers(
                "inline",
                "Inline suggestions",
                settings.provider,
                settings.model,
                &self.model,
                cx,
                Presenter::inline_select_provider,
                Presenter::inline_select_model,
            ))
            .when(incomplete, |d| {
                d.child(
                    said(
                        "inline-incomplete",
                        "Choose a provider and model for it to work.",
                    )
                    .text_size(px(theme::SMALL))
                    .text_color(p.warning),
                )
            })
            .children(error.map(|e| {
                said("inline-error", format!("Last inline request failed: {e}"))
                    .text_size(px(theme::SMALL))
                    .text_color(p.danger)
            }))
    }
}

/// The word for what the statement would do, coloured by how much it would change.
fn badge(kind: StatementKind, cx: &App) -> impl IntoElement + use<> {
    let p = palette(cx);
    let (fill, color) = match kind {
        StatementKind::Read => (p.accent_soft, p.success),
        StatementKind::Write => (p.warning_soft, p.warning),
        StatementKind::Ddl | StatementKind::Admin => (p.danger_soft, p.danger),
        StatementKind::Unknown => (p.surface, p.text_muted),
    };
    said("statement-kind", statement_label(kind))
        .px_1p5()
        .rounded(px(4.))
        .bg(fill)
        .text_color(color)
        .font_bold()
        .text_size(px(theme::TINY))
}

pub(crate) struct AiPanel {
    model: Entity<Model>,
    provider: Entity<AiProvider>,
    inline: Entity<InlineSettings>,
    input: BoundArea,
    inline_shown: bool,
    _subscription: Subscription,
}

impl AiPanel {
    pub fn new(model: Entity<Model>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let typed = model.read(cx).presenter().ai.input.clone();
        let input = BoundArea::new(&model, typed, |p, text| p.ai.input = text, window, cx);
        let provider = cx.new(|cx| AiProvider::new(model.clone(), window, cx));
        let inline = cx.new(|cx| InlineSettings::new(model.clone(), cx));
        let subscription = watch(&model, cx);
        Self {
            model,
            provider,
            inline,
            input,
            inline_shown: false,
            _subscription: subscription,
        }
    }

    fn reply(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = palette(cx);
        let presenter = self.model.read(cx).presenter();
        let ai = &presenter.ai;
        let mut out: Vec<AnyElement> = Vec::new();
        let small = |text: &'static str| div().text_size(px(theme::SMALL)).child(text);
        if ai.mode == AiMode::Chat && !ai.chat.is_empty() {
            out.push(
                div()
                    .flex()
                    .justify_between()
                    .child(said("conversation", "Conversation").font_bold())
                    .child(
                        Button::new("clear-chat")
                            .link()
                            .small()
                            .label("Clear")
                            .accessibility_label("Clear the conversation")
                            .on_click(telling(&self.model, |p| p.ai.clear_chat())),
                    )
                    .into_any_element(),
            );
            for (ix, message) in ai.chat.iter().enumerate() {
                let who = if message.role == Speaker::User {
                    "You"
                } else {
                    "Assistant"
                };
                out.push(
                    div()
                        .flex()
                        .flex_col()
                        .child(small(who).text_color(p.text_muted))
                        .child(said(("chat", ix), message.content.clone()))
                        .into_any_element(),
                );
            }
        }
        let Some(run) = &ai.run else {
            out.push(muted("Replies appear here.", cx).into_any_element());
            return out;
        };
        out.push(
            said("ai-prompt", run.prompt.clone())
                .text_color(p.text_muted)
                .into_any_element(),
        );
        match &run.state {
            AiRunState::Streaming => out.push(if run.text.is_empty() {
                busy("Waiting for the model...", cx).into_any_element()
            } else {
                said("ai-text", run.text.clone()).into_any_element()
            }),
            AiRunState::Failed(message) => {
                if !run.text.is_empty() {
                    out.push(said("ai-text", run.text.clone()).into_any_element());
                }
                out.push(
                    said("ai-error", message.clone())
                        .text_color(p.danger)
                        .into_any_element(),
                );
            }
            AiRunState::Done(reply) => self.done(reply, &mut out, cx),
        }
        out
    }

    fn done(&self, reply: &AssistReply, out: &mut Vec<AnyElement>, cx: &App) {
        let p = palette(cx);
        if let Some(warning) = &reply.warning {
            out.push(
                said("ai-warning", warning.clone())
                    .text_color(p.warning)
                    .into_any_element(),
            );
        }
        let Some(sql) = reply.sql.clone() else {
            out.push(said("ai-text", reply.text.clone()).into_any_element());
            return;
        };
        out.push(
            div()
                .flex()
                .items_center()
                .gap_2()
                .children(
                    reply
                        .safety
                        .as_ref()
                        .and_then(|s| s.overall())
                        .map(|kind| badge(kind, cx)),
                )
                .child(note("Review it before running", cx))
                .into_any_element(),
        );
        if let Some(error) = reply.safety.as_ref().and_then(|s| s.parse_error.as_ref()) {
            out.push(
                said("ai-unparsed", format!("Could not parse this SQL: {error}"))
                    .text_size(px(theme::SMALL))
                    .text_color(p.warning)
                    .into_any_element(),
            );
        }
        out.push(
            div()
                .p_2()
                .rounded(px(6.))
                .border_1()
                .border_color(p.border)
                .bg(p.bg)
                .font_family(mono(cx))
                .text_size(px(theme::SMALL))
                .child(said("ai-sql", sql.clone()))
                .into_any_element(),
        );
        out.push(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(
                    Button::new("insert-sql")
                        .outline()
                        .small()
                        .label("Insert into editor")
                        .on_click(telling(&self.model, |p| p.ai_insert_sql(false))),
                )
                .child(
                    Button::new("replace-sql")
                        .outline()
                        .small()
                        .label("Replace editor")
                        .on_click(telling(&self.model, |p| p.ai_insert_sql(true))),
                )
                .child(
                    Button::new("copy-sql")
                        .outline()
                        .small()
                        .label("Copy")
                        .accessibility_label("Copy the SQL")
                        .on_click({
                            let model = self.model.clone();
                            move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(sql.clone()));
                                tell(&model, cx, |p| p.status_info("Copied the SQL"));
                            }
                        }),
                )
                .into_any_element(),
        );
        if !reply.explanation.is_empty() {
            out.push(said("ai-explanation", reply.explanation.clone()).into_any_element());
        }
        if let Some(usage) = reply.usage {
            out.push(
                note(
                    format!(
                        "{} input / {} output tokens",
                        usage.input_tokens, usage.output_tokens
                    ),
                    cx,
                )
                .into_any_element(),
            );
        }
    }
}

fn mono(cx: &App) -> SharedString {
    use gpui_kit::component::ActiveTheme as _;
    cx.theme().mono_font_family.clone()
}

impl Render for AiPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let typed = self.model.read(cx).presenter().ai.input.clone();
        self.input.sync(&typed, window, cx);
        let presenter = self.model.read(cx).presenter();
        let mode = presenter.ai.mode;
        let include = presenter.ai.include_rows;
        let streaming = presenter.ai.is_streaming();
        let modes = choices(
            "ai-mode",
            AiMode::ALL.map(|m| (m, SharedString::from(m.label()), true)),
            &mode,
            &self.model,
            |p, mode| p.ai.mode = mode,
        );
        let input_label = if mode == AiMode::Chat {
            "Message"
        } else {
            "What you want"
        };
        let reply = self.reply(cx);
        let share = self.model.clone();
        let inline_shown = self.inline_shown;
        div()
            .id("ai-panel")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.provider.clone())
            .child(modes)
            .child(note(mode.about(), cx))
            .when(mode.takes_input(), |d| {
                d.child(self.input.textarea(input_label).h(px(72.)).flex_shrink_0())
            })
            .child(
                Checkbox::new("share-rows")
                    .small()
                    .checked(include)
                    .label(SHARE_ROWS)
                    .accessibility_label(SHARE_ROWS)
                    .on_change(move |on: &bool, _, cx| {
                        let on = *on;
                        tell(&share, cx, |p| p.ai.include_rows = on);
                    }),
            )
            .when(include, |d| {
                d.child(
                    said("rows-will-be-sent", ROWS_WILL_BE_SENT)
                        .text_size(px(theme::SMALL))
                        .text_color(p.warning),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("ai-ask")
                            .primary()
                            .small()
                            .label("Ask")
                            .disabled(streaming)
                            .on_click(telling(&self.model, move |p| p.ai_ask(mode))),
                    )
                    .child(
                        Button::new("ai-preview")
                            .outline()
                            .small()
                            .label("Show what is sent")
                            .on_click(telling(&self.model, move |p| p.ai_preview(mode))),
                    )
                    .when(streaming, |d| {
                        d.child(
                            Button::new("ai-stop")
                                .outline()
                                .small()
                                .label("Stop")
                                .on_click(telling(&self.model, Presenter::ai_stop)),
                        )
                        .child(Spinner::new().small())
                    }),
            )
            .child(note(WHAT_IS_SENT, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(p.border)
                    .children(reply),
            )
            .child(
                div().pt_2().border_t_1().border_color(p.border).child(
                    Button::new("inline-section")
                        .ghost()
                        .small()
                        .icon(if inline_shown {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        })
                        .label("Inline suggestions")
                        .aria_expanded(inline_shown)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.inline_shown = !this.inline_shown;
                            cx.notify();
                        })),
                ),
            )
            .when(inline_shown, |d| d.child(self.inline.clone()))
    }
}

/// The bar under the editor: the same assistant in one line. The reply is a draft that reaches
/// the editor only on "Insert draft".
pub(crate) struct AiBar {
    model: Entity<Model>,
    input: Bound,
    _subscription: Subscription,
}

fn ask_from_bar(p: &mut Presenter) {
    if !p.ai.input.trim().is_empty() {
        p.ai_ask(AiMode::Generate);
    }
}

impl AiBar {
    pub fn new(model: Entity<Model>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = Bound::new(
            &model,
            BoundSpec::new("")
                .placeholder("Ask in plain language, stay in your query.")
                .enter(ask_from_bar),
            |p, text| p.ai.input = text,
            window,
            cx,
        );
        let subscription = watch(&model, cx);
        Self {
            model,
            input,
            _subscription: subscription,
        }
    }

    /// The "ask the AI" shortcut: puts the keyboard in the bar, if it takes a question now.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let presenter = self.model.read(cx).presenter();
        if presenter.ai.run.is_some() || presenter.ai.ready().is_err() {
            return false;
        }
        self.input.state.focus_handle(cx).focus(window, cx);
        true
    }
}

impl Render for AiBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let typed = self.model.read(cx).presenter().ai.input.clone();
        self.input.sync(&typed, window, cx);
        let presenter = self.model.read(cx).presenter();
        let ready = presenter.ai.ready().is_ok();
        let hint = presenter.keymap.hint(Action::AskAi).unwrap_or_default();
        let bar = div()
            .id("ai-bar")
            .role(Role::Region)
            .aria_label("Ask the AI")
            .test_support()
            .flex()
            .items_center()
            .gap_2()
            .mx_3()
            .my_1()
            .px_3()
            .py_1()
            .flex_shrink_0()
            .rounded(px(8.))
            .border_1()
            .border_color(p.border)
            .bg(p.surface)
            .child(div().text_color(p.accent).child("\u{2726}"));
        let Some(run) = &presenter.ai.run else {
            return bar
                .when(ready, |d| {
                    d.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.input.input("Ask in plain language")),
                    )
                    .child(note(
                        format!("Schema only \u{00B7} no row data  {hint}"),
                        cx,
                    ))
                })
                .when(!ready, |d| {
                    d.child(div().flex_1().min_w_0().truncate().child(muted(
                        "Choose an AI provider and model to ask questions.",
                        cx,
                    )))
                    .child(
                        Button::new("set-up-ai")
                            .outline()
                            .small()
                            .label("Set up AI")
                            .on_click(telling(&self.model, Presenter::open_ai_panel)),
                    )
                });
        };
        let (line, color) = match &run.state {
            AiRunState::Streaming => ("Drafting...".to_owned(), p.text_muted),
            AiRunState::Failed(e) => (e.clone(), p.danger),
            AiRunState::Done(reply) => (
                format!(
                    "{}  Your query stays unchanged until you insert.",
                    draft_summary(reply)
                ),
                p.text_muted,
            ),
        };
        let streaming = matches!(run.state, AiRunState::Streaming);
        let draft = matches!(&run.state, AiRunState::Done(r) if r.sql.is_some());
        bar.child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .max_w(px(220.))
                        .flex_shrink_0()
                        .truncate()
                        .font_semibold()
                        .child(run.prompt.clone()),
                )
                .when(streaming, |d| d.child(Spinner::new().small()))
                .child(
                    said("ai-bar-state", line)
                        .min_w_0()
                        .truncate()
                        .text_color(color),
                ),
        )
        .when(streaming, |d| {
            d.child(
                Button::new("ai-bar-stop")
                    .outline()
                    .small()
                    .label("Stop")
                    .accessibility_label("Stop drafting")
                    .on_click(telling(&self.model, Presenter::ai_stop)),
            )
        })
        .when(draft, |d| {
            d.child(
                Button::new("insert-draft")
                    .primary()
                    .small()
                    .label("Insert draft")
                    .on_click(telling(&self.model, |p| {
                        p.ai_insert_sql(false);
                        p.ai_dismiss();
                    })),
            )
        })
        .when(!streaming, |d| {
            d.child(
                Button::new("dismiss-draft")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Close)
                    .accessibility_label("Dismiss the draft")
                    .on_click(telling(&self.model, Presenter::ai_dismiss)),
            )
        })
    }
}
