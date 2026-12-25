//! The assistant, inline suggestions and the settings dialog.
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod common;

use std::time::Duration;

use application::llm::{SafetyReport, StatementKind};
use application::ports::ModelInfo;
use application::usecases::{
    AiSettings, AssistReply, InlineCompletion, InlineSettings, PromptPreview, ThemePreference,
};
use client_core::ai::ROWS_WILL_BE_SENT;
use client_core::presenter::Dialog;
use client_core::{AiId, AiTask, Command, Event};
use common::{Harness, Server, Start, customers};
use domain::{ChatMessage, ModelId, ProviderId};
use gpui_kit::TestAppContext;
use sql_tools::{Suggestion, SuggestionKind, SuggestionSource};

const PAUSE: Duration = Duration::from_millis(500);

fn start() -> Start {
    Start {
        providers: vec![("ollama", false), ("openai", true)],
        ..Start::default()
    }
}

fn models(h: &mut Harness<'_>) {
    h.event(Event::Models {
        provider: ProviderId::new("ollama"),
        result: Ok(vec![ModelInfo {
            id: ModelId::new("small"),
            display_name: "Small".into(),
        }]),
    });
}

/// A connected server with the assistant set up.
fn assistant(h: &mut Harness<'_>) -> Server {
    let server = h.connected();
    h.event(Event::AiSettings(Ok(AiSettings {
        provider: Some(ProviderId::new("ollama")),
        model: Some(ModelId::new("small")),
    })));
    models(h);
    h.asked();
    server
}

fn panel(h: &mut Harness<'_>) {
    h.key("ctrl-h");
    h.press_on("AI assistant");
    h.asked();
}

fn asked_of_the_model(h: &mut Harness<'_>) -> client_core::AiAsk {
    let sent = h.asked();
    match sent.as_slice() {
        [Command::AiAsk(ask)] => (**ask).clone(),
        _ => panic!("{sent:?}"),
    }
}

fn reply(sql: &str, kind: StatementKind) -> AssistReply {
    AssistReply {
        text: format!("Here.\n```sql\n{sql}\n```"),
        sql: Some(sql.into()),
        explanation: "Here.".into(),
        safety: Some(SafetyReport {
            statements: vec![kind],
            parse_error: None,
        }),
        warning: None,
        usage: None,
    }
}

fn finish(h: &mut Harness<'_>, id: AiId, result: Result<AssistReply, String>) {
    h.event(Event::AiFinished { id, result });
}

fn never_run(sent: &[Command]) {
    assert!(
        !sent.iter().any(|c| matches!(c, Command::Execute { .. })),
        "generated SQL is never run: {sent:?}"
    );
}

#[gpui_kit::test]
fn generated_sql_streams_in_is_inserted_and_never_run(cx: &mut TestAppContext) {
    let mut h = Harness::start(cx, start());
    assistant(&mut h);
    panel(&mut h);
    h.press_on("What you want");
    h.type_text("remove lost orders");
    assert!(h.asked().is_empty(), "typing sends nothing");
    h.click("ai-ask");
    let ask = asked_of_the_model(&mut h);
    assert!(matches!(
        &ask.task,
        AiTask::Generate { question, current_sql: None } if question == "remove lost orders"
    ));
    assert!(ask.sample_rows.is_none());
    assert!(h.shows("Waiting for the model..."));
    h.event(Event::AiText {
        id: ask.id,
        text: "Deleting".into(),
    });
    h.event(Event::AiText {
        id: ask.id,
        text: " them.".into(),
    });
    assert!(h.shows("Deleting them."));
    finish(
        &mut h,
        ask.id,
        Ok(reply("delete from orders", StatementKind::Write)),
    );
    assert!(h.shows("WRITE") && h.shows("delete from orders"));
    assert_eq!(h.text(), "", "the reply waits to be asked in");
    h.click("insert-sql");
    assert_eq!(h.text(), "delete from orders");
    h.click("insert-sql");
    assert_eq!(h.text(), "delete from orders\n\ndelete from orders");
    h.click("replace-sql");
    assert_eq!(h.text(), "delete from orders");
    h.click("copy-sql");
    assert_eq!(h.clipboard(), "delete from orders");
    h.advance(Duration::from_secs(5));
    never_run(&h.asked());
}

#[gpui_kit::test]
fn the_other_tasks_send_what_they_work_on_and_stop_stops(cx: &mut TestAppContext) {
    let mut h = Harness::start(cx, start());
    let server = assistant(&mut h);
    h.type_text("select nmae from customers");
    h.key("escape");
    panel(&mut h);

    h.press_on("Explain");
    h.click("ai-ask");
    let ask = asked_of_the_model(&mut h);
    assert!(matches!(&ask.task, AiTask::Explain { sql } if sql == "select nmae from customers"));
    h.click("ai-stop");
    assert!(matches!(
        h.asked().as_slice(),
        [Command::AiStop(id)] if *id == ask.id
    ));
    finish(&mut h, ask.id, Err("stopped".into()));
    assert!(h.shows("stopped") && h.try_find("ai-stop").is_none());

    h.press_on("Optimize");
    h.click("ai-ask");
    let ask = asked_of_the_model(&mut h);
    assert!(matches!(ask.task, AiTask::Optimize { .. }));
    finish(&mut h, ask.id, Ok(reply("select 1", StatementKind::Read)));
    assert!(h.shows("READ"));

    h.press_on("Fix");
    h.click("ai-ask");
    assert!(h.asked().is_empty());
    assert!(h.shows("Nothing to fix: the last run of this tab did not fail."));
    h.press_on("SQL editor");
    h.key("ctrl-enter");
    h.event(Event::QueryFinished {
        tab: server.tab,
        result: Err("column nmae does not exist".into()),
    });
    h.asked();
    h.click("fix-with-ai");
    let ask = asked_of_the_model(&mut h);
    assert!(
        matches!(&ask.task, AiTask::Fix { error, .. } if error == "column nmae does not exist")
    );
    finish(
        &mut h,
        ask.id,
        Ok(reply("select name from customers", StatementKind::Read)),
    );

    h.press_on("Chat");
    h.press_on("Message");
    h.type_text("what is here?");
    h.click("ai-ask");
    let ask = asked_of_the_model(&mut h);
    assert!(matches!(&ask.task, AiTask::Chat { history, .. } if history.is_empty()));
    finish(&mut h, ask.id, Ok(reply("select 2", StatementKind::Read)));
    assert!(h.shows("Conversation") && h.shows("what is here?"));
    h.press_on("Clear the conversation");
    assert!(h.presenter(|p| p.ai.chat.is_empty()));
}

#[gpui_kit::test]
fn rows_are_shared_with_one_request_only_and_what_is_sent_can_be_seen(cx: &mut TestAppContext) {
    let mut h = Harness::start(cx, start());
    let server = assistant(&mut h);
    h.run(&server, "select * from customers", customers());
    panel(&mut h);
    h.press_on("Explain");
    h.press_on(client_core::ai::SHARE_ROWS);
    assert!(h.shows(ROWS_WILL_BE_SENT));

    h.click("ai-preview");
    let sent = h.asked();
    let [Command::AiPreview(ask)] = sent.as_slice() else {
        panic!("{sent:?}");
    };
    assert_eq!(ask.sample_rows.as_ref().map(|r| r.rows.len()), Some(3));
    h.event(Event::AiPreview(PromptPreview {
        provider: ProviderId::new("ollama"),
        model: ModelId::new("small"),
        template: "explain/1".into(),
        system: "You explain SQL.".into(),
        messages: vec![ChatMessage::user("select * from customers")],
        includes_sample_rows: true,
        schema_tables_sent: 2,
        schema_tables_total: 3,
    }));
    assert_eq!(h.dialog(), Some(Dialog::AiPreview));
    assert!(h.shows("Schema: 2 of 3 tables. Row data: INCLUDED (you ticked the box)."));
    assert!(h.shows("You explain SQL."));
    h.key("escape");
    assert_eq!(h.dialog(), None);

    h.click("ai-ask");
    let ask = asked_of_the_model(&mut h);
    assert!(ask.sample_rows.is_some());
    finish(&mut h, ask.id, Ok(reply("select 1", StatementKind::Read)));
    assert!(!h.shows(ROWS_WILL_BE_SENT), "the tick does not carry over");
    h.click("ai-ask");
    assert!(asked_of_the_model(&mut h).sample_rows.is_none());
}

#[gpui_kit::test]
fn a_key_is_saved_and_never_shown_again(cx: &mut TestAppContext) {
    let mut h = Harness::start(cx, start());
    h.connected();
    panel(&mut h);
    h.press_on("Assistant provider: Choose provider");
    h.press_on("openai");
    assert!(
        h.asked()
            .iter()
            .any(|c| matches!(c, Command::ListModels(_)))
    );
    h.press_on("API key");
    h.type_text("sk-secret");
    h.press_on("Save key");
    let sent = h.asked();
    assert!(
        matches!(sent.as_slice(), [Command::SaveApiKey { .. }]),
        "{sent:?}"
    );
    assert!(!h.labels().iter().any(|l| l.contains("sk-secret")));
    assert!(h.presenter(|p| p.ai.api_key_input.is_empty()));
}

#[gpui_kit::test]
fn the_bar_under_the_editor_drafts_and_inserts(cx: &mut TestAppContext) {
    let mut h = Harness::start(cx, start());
    assistant(&mut h);
    h.key("ctrl-i");
    h.type_text("count customers");
    h.key("enter");
    let ask = asked_of_the_model(&mut h);
    assert!(matches!(ask.task, AiTask::Generate { .. }));
    finish(
        &mut h,
        ask.id,
        Ok(reply("select count(*) from customers", StatementKind::Read)),
    );
    assert_eq!(h.text(), "");
    h.click("insert-draft");
    assert_eq!(h.text(), "select count(*) from customers");
    never_run(&h.asked());
}

#[gpui_kit::test]
fn without_a_model_the_shortcut_opens_the_panel_to_set_one_up(cx: &mut TestAppContext) {
    let mut h = Harness::start(cx, start());
    h.connected();
    assert!(h.shows("Choose an AI provider and model to ask questions."));
    h.key("ctrl-i");
    assert!(h.shows_id("side-panel") && h.shows("Replies appear here."));
}

fn inline_on(h: &mut Harness<'_>) {
    h.event(Event::InlineSettings(Ok(InlineSettings {
        enabled: true,
        provider: Some(ProviderId::new("ollama")),
        model: Some(ModelId::new("small")),
    })));
    h.asked();
}

/// Everything that would reach a provider.
fn to_a_provider(sent: &[Command]) -> usize {
    sent.iter()
        .filter(|c| {
            matches!(
                c,
                Command::InlineSuggest { .. } | Command::AiAsk(_) | Command::AiPreview(_)
            )
        })
        .count()
}

fn completion(text: &str) -> InlineCompletion {
    InlineCompletion {
        suggestion: Suggestion {
            range: 0..0,
            text: text.into(),
            kind: SuggestionKind::Inline,
            source: SuggestionSource::Llm,
            detail: None,
            label: None,
            matches: Vec::new(),
            exact: false,
            placeholders: Vec::new(),
            doc: None,
        },
        safety: Some(StatementKind::Read),
    }
}

/// Types, closes the popup and waits past the debounce.
fn pause_after(h: &mut Harness<'_>, text: &str) -> Vec<Command> {
    h.type_text(text);
    h.key("escape");
    h.advance(PAUSE);
    h.advance(PAUSE);
    h.asked()
}

#[gpui_kit::test]
fn nothing_is_sent_to_a_provider_while_inline_suggestions_are_off(cx: &mut TestAppContext) {
    let mut h = Harness::start(cx, start());
    assistant(&mut h);
    let sent = pause_after(&mut h, "select * from customers where ");
    assert_eq!(to_a_provider(&sent), 0, "{sent:?}");
    // With a provider and model chosen for them, but the switch off.
    h.event(Event::InlineSettings(Ok(InlineSettings {
        enabled: false,
        provider: Some(ProviderId::new("ollama")),
        model: Some(ModelId::new("small")),
    })));
    h.asked();
    let sent = pause_after(&mut h, "id > 1 and ");
    assert_eq!(to_a_provider(&sent), 0, "{sent:?}");
}

#[gpui_kit::test]
fn a_suggestion_is_ghost_text_that_tab_accepts(cx: &mut TestAppContext) {
    let mut h = Harness::start(cx, start());
    assistant(&mut h);
    inline_on(&mut h);
    h.type_text("select * from cus");
    // The completion popup comes first: nothing is asked while it is open.
    assert!(h.shows_id("completion"));
    h.advance(PAUSE);
    h.advance(PAUSE);
    assert_eq!(to_a_provider(&h.asked()), 0);
    h.key("escape");
    h.advance(PAUSE);
    h.advance(PAUSE);
    let sent = h.asked();
    let Some(Command::InlineSuggest {
        id, text, cursor, ..
    }) = sent
        .iter()
        .find(|c| to_a_provider(std::slice::from_ref(c)) == 1)
    else {
        panic!("{sent:?}");
    };
    assert_eq!((text.as_str(), *cursor), ("select * from cus", 17));
    let id = *id;
    h.event(Event::InlineText {
        id,
        completion: completion("tomers\nwhere id = 1"),
    });
    assert_eq!(
        h.label("ghost-text"),
        "Suggestion, Tab to accept: tomers\nwhere id = 1"
    );
    assert_eq!(h.text(), "select * from cus", "not part of the text");
    h.key("tab");
    assert_eq!(h.text(), "select * from customers\nwhere id = 1");
    assert!(h.try_find("ghost-text").is_none());
    never_run(&h.asked());
}

#[gpui_kit::test]
fn typing_on_or_switching_off_drops_the_request(cx: &mut TestAppContext) {
    let mut h = Harness::start(cx, start());
    assistant(&mut h);
    inline_on(&mut h);
    let request = |sent: &[Command]| {
        sent.iter().find_map(|c| match c {
            Command::InlineSuggest { id, .. } => Some(*id),
            _ => None,
        })
    };
    let sent = pause_after(&mut h, "select 1 ");
    let first = request(&sent).expect("asked");
    h.type_text("+");
    let sent = h.asked();
    assert!(
        sent.iter()
            .any(|c| matches!(c, Command::InlineCancel(id) if *id == first)),
        "{sent:?}"
    );
    let sent = pause_after(&mut h, " 2 ");
    let second = request(&sent).expect("asked again");
    // Off, from the palette: what runs is cancelled and nothing more is sent.
    h.click("open-palette");
    h.type_text("inline ai");
    h.key("enter");
    let sent = h.asked();
    assert!(
        sent.iter()
            .any(|c| matches!(c, Command::InlineCancel(id) if *id == second)),
        "{sent:?}"
    );
    h.press_on("SQL editor");
    let sent = pause_after(&mut h, "from x ");
    assert_eq!(to_a_provider(&sent), 0, "{sent:?}");
}

#[gpui_kit::test]
fn the_switch_is_off_until_turned_on_beside_its_warning(cx: &mut TestAppContext) {
    let mut h = Harness::start(cx, start());
    assistant(&mut h);
    h.press_on("Settings");
    assert_eq!(h.dialog(), Some(Dialog::Settings));
    assert!(h.presenter(|p| !p.inline.settings.enabled));
    assert!(h.labels().iter().any(|l| {
        l.starts_with("While this is on, after each pause in typing the text around your cursor")
    }));
    assert!(to_a_provider(&h.asked()) == 0);
}

#[gpui_kit::test]
fn the_settings_dialog_changes_and_saves_the_preferences(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.connected();
    h.press_on("Settings");
    h.press_on("Dark");
    h.press_on("Results panel");
    h.press_on("Underline unknown names");
    let saved: Vec<_> = h
        .asked()
        .into_iter()
        .filter_map(|c| match c {
            Command::SaveUiPrefs(p) => Some(p),
            _ => None,
        })
        .collect();
    let last = saved.last().expect("saved");
    assert_eq!(last.theme, ThemePreference::Dark);
    assert!(!last.results && !last.diagnostics);
    h.click("settings-storage");
    assert_eq!(h.dialog(), Some(Dialog::Storage));
    h.key("escape");
    h.click("close-settings");
    assert_eq!(h.dialog(), None);
}
