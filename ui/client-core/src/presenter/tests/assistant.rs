use super::*;

#[test]
fn startup_loads_ai_settings_and_key_status_only_for_keyed_providers() {
    let mut p = Presenter::new(vec![], fake_providers());
    let cmds = p.take_commands();
    assert!(
        matches!(cmds[0], Command::LoadConnections) && matches!(cmds[1], Command::LoadAiSettings)
    );
    assert!(matches!(cmds[2], Command::LoadInlineSettings));
    assert!(matches!(&cmds[3], Command::LoadApiKeyStatus(id) if id.as_str() == "cloud"));
    assert!(matches!(cmds[4], Command::LoadUiPrefs));
    assert!(matches!(cmds[5], Command::LoadDestinations));
    assert!(matches!(cmds[6], Command::LoadSavedQueries));
    assert_eq!(cmds.len(), 7);
}

#[test]
fn changing_the_theme_saves_it_once_and_ignores_no_ops() {
    let mut p = presenter();
    p.set_theme(ThemePreference::System); // already the default
    assert!(p.take_commands().is_empty());
    p.set_theme(ThemePreference::Dark);
    assert!(matches!(
        p.take_commands().as_slice(),
        [Command::SaveUiPrefs(prefs)] if prefs.theme == ThemePreference::Dark
    ));
}

#[test]
fn panel_toggles_flip_and_save_the_whole_layout() {
    let mut p = presenter();
    assert!(p.prefs.explorer && p.prefs.results, "shown by default");
    assert!(!p.prefs.side_panel, "the History/AI panel is opt-in");
    p.toggle_explorer();
    p.toggle_results();
    p.toggle_side_panel();
    let cmds = p.take_commands();
    assert_eq!(cmds.len(), 3);
    assert!(matches!(
        cmds.last(),
        Some(Command::SaveUiPrefs(prefs))
            if !prefs.explorer && !prefs.results && prefs.side_panel
    ));
}

#[test]
fn loaded_layout_replaces_the_defaults_and_errors_are_reported() {
    let mut p = presenter();
    let saved = UiPrefs {
        theme: ThemePreference::Light,
        explorer: false,
        results: true,
        side_panel: false,
        all_databases: false,
        table_aliases: true,
        diagnostics: true,
    };
    p.handle(Event::UiPrefs(Ok(saved)));
    assert_eq!(p.prefs, saved);
    p.handle(Event::UiPrefs(Err("disk full".into())));
    assert!(matches!(&p.status, Some(Status::Error(m)) if m.contains("disk full")));
    assert_eq!(p.prefs, saved, "an error keeps what was loaded");
}

#[test]
fn saved_settings_trigger_a_model_listing() {
    let (mut p, _) = ai_ready();
    p.handle(Event::AiSettings(Ok(AiSettings {
        provider: Some(ProviderId::new("local")),
        model: Some(ModelId::new("m")),
    })));
    assert!(
        matches!(p.take_commands().as_slice(), [Command::ListModels(id)] if id.as_str() == "local")
    );
    // A provider that is no longer registered is ignored instead of selected.
    p.handle(Event::AiSettings(Ok(AiSettings {
        provider: Some(ProviderId::new("gone")),
        model: None,
    })));
    assert_eq!(p.ai.settings.provider, Some(ProviderId::new("local")));
}

#[test]
fn asking_needs_a_provider_a_model_and_a_key() {
    let mut p = Presenter::new(
        vec![(DriverKind::new("postgres"), Dialect::ANSI)],
        fake_providers(),
    );
    p.take_commands();
    p.ai.input = "list customers".into();
    p.ai_ask(AiMode::Generate);
    assert!(matches!(&p.status, Some(Status::Error(m)) if m.contains("provider")));
    assert!(p.take_commands().is_empty());

    p.ai_select_provider(ProviderId::new("cloud"));
    p.take_commands();
    p.ai_ask(AiMode::Generate);
    assert!(matches!(&p.status, Some(Status::Error(m)) if m.contains("model")));
    p.ai_select_model(ModelId::new("big"));
    p.take_commands();
    p.ai_ask(AiMode::Generate);
    assert!(
        matches!(&p.status, Some(Status::Error(m)) if m.contains("API key")),
        "{:?}",
        p.status
    );
    assert!(p.take_commands().is_empty());
}

#[test]
fn generate_sends_schema_and_question_but_no_rows_by_default() {
    let (mut p, tab) = ai_ready();
    p.tab_mut(tab).expect("tab").state = TabState::Done(rows(20));
    p.ai.input = "list customers".into();
    p.ai_ask(AiMode::Generate);

    let ask = only_ask(&mut p);
    assert_eq!((ask.provider.as_str(), ask.model.as_str()), ("local", "m"));
    assert!(
        matches!(&ask.task, AiTask::Generate { question, current_sql: None } if question == "list customers")
    );
    assert_eq!(ask.schema.tables().count(), 1);
    assert!(ask.sample_rows.is_none(), "rows are opt-in");
    assert!(p.ai.is_streaming());
    assert_eq!(p.right_panel, RightPanel::Ai);
    assert!(p.ai.input.is_empty(), "the question is consumed");
}

#[test]
fn sample_rows_are_shared_only_when_ticked_limited_and_for_one_request_only() {
    let (mut p, tab) = ai_ready();
    p.tab_mut(tab).expect("tab").state = TabState::Done(rows(20));
    p.ai.input = "q".into();
    p.ai.include_rows = true;
    p.ai_ask(AiMode::Generate);
    let ask = only_ask(&mut p);
    assert_eq!(ask.sample_rows.expect("rows").rows.len(), 5);
    assert!(!p.ai.include_rows, "the opt-in does not carry over");

    p.handle(Event::AiFinished {
        id: ask.id,
        result: Ok(reply("x", None)),
    });
    p.ai.input = "again".into();
    p.ai_ask(AiMode::Generate);
    assert!(only_ask(&mut p).sample_rows.is_none());
}

#[test]
fn ticking_the_box_without_a_result_sends_no_rows() {
    let (mut p, _) = ai_ready();
    p.ai.input = "q".into();
    p.ai.include_rows = true;
    p.ai_ask(AiMode::Generate);
    assert!(only_ask(&mut p).sample_rows.is_none());
}

#[test]
fn the_editor_sql_travels_with_generate_and_is_required_for_explain_and_optimize() {
    let (mut p, tab) = ai_ready();
    p.ai_ask(AiMode::Explain);
    assert!(matches!(p.status, Some(Status::Error(_))));
    assert!(p.take_commands().is_empty());

    p.tab_mut(tab).expect("tab").text = "select 1".into();
    p.ai_ask(AiMode::Explain);
    assert!(matches!(only_ask(&mut p).task, AiTask::Explain { sql } if sql == "select 1"));
    p.handle(Event::AiFinished {
        id: crate::bridge::AiId(1),
        result: Ok(reply("x", None)),
    });
    p.ai_ask(AiMode::Optimize);
    assert!(matches!(only_ask(&mut p).task, AiTask::Optimize { .. }));
    p.handle(Event::AiFinished {
        id: crate::bridge::AiId(2),
        result: Ok(reply("x", None)),
    });

    p.ai.input = "only top 3".into();
    p.ai_ask(AiMode::Generate);
    assert!(
        matches!(only_ask(&mut p).task, AiTask::Generate { current_sql: Some(s), .. } if s == "select 1")
    );
}

#[test]
fn fix_uses_the_statement_that_failed_not_the_edited_text() {
    let (mut p, tab) = ai_ready();
    p.ai_fix_last_error();
    assert!(matches!(&p.status, Some(Status::Error(m)) if m.contains("Nothing to fix")));

    p.tab_mut(tab).expect("tab").text = "SELECT nam FROM customers".into();
    p.run(tab);
    p.take_commands();
    p.handle(Event::QueryFinished {
        tab,
        result: Err("column nam does not exist".into()),
    });
    p.take_commands();
    p.tab_mut(tab).expect("tab").text = "something else now".into();

    p.ai_fix_last_error();
    let ask = only_ask(&mut p);
    assert!(matches!(&ask.task, AiTask::Fix { sql, error }
        if sql == "SELECT nam FROM customers" && error == "column nam does not exist"));
}

#[test]
fn replies_stream_in_and_stale_events_are_ignored() {
    let (mut p, _) = ai_ready();
    p.ai.input = "q".into();
    p.ai_ask(AiMode::Generate);
    let id = only_ask(&mut p).id;

    p.handle(Event::AiText {
        id,
        text: "SELECT ".into(),
    });
    p.handle(Event::AiText {
        id,
        text: "1".into(),
    });
    p.handle(Event::AiText {
        id: crate::bridge::AiId(999),
        text: "NOISE".into(),
    });
    assert_eq!(p.ai.run.as_ref().map(|r| r.text.as_str()), Some("SELECT 1"));

    p.handle(Event::AiFinished {
        id: crate::bridge::AiId(999),
        result: Err("stale".into()),
    });
    assert!(
        p.ai.is_streaming(),
        "an old request cannot end the current one"
    );
    p.handle(Event::AiFinished {
        id,
        result: Ok(reply("SELECT 1", Some("SELECT 1"))),
    });
    assert!(!p.ai.is_streaming());
    assert!(matches!(
        p.ai.run.as_ref().map(|r| &r.state),
        Some(AiRunState::Done(_))
    ));
}

#[test]
fn a_second_ask_while_streaming_is_ignored_and_stop_only_works_while_streaming() {
    let (mut p, _) = ai_ready();
    p.ai_stop();
    assert!(p.take_commands().is_empty());
    p.ai.input = "q".into();
    p.ai_ask(AiMode::Generate);
    let id = only_ask(&mut p).id;
    p.ai.input = "another".into();
    p.ai_ask(AiMode::Generate);
    assert!(p.take_commands().is_empty());
    p.ai_stop();
    assert!(matches!(p.take_commands().as_slice(), [Command::AiStop(i)] if *i == id));
}

#[test]
fn failures_are_reported_and_keep_the_streamed_text() {
    let (mut p, _) = ai_ready();
    p.ai.input = "q".into();
    p.ai_ask(AiMode::Generate);
    let id = only_ask(&mut p).id;
    p.handle(Event::AiText {
        id,
        text: "partial".into(),
    });
    p.handle(Event::AiFinished {
        id,
        result: Err("rate limited".into()),
    });
    let run = p.ai.run.as_ref().expect("run");
    assert_eq!(run.text, "partial");
    assert!(matches!(&run.state, AiRunState::Failed(m) if m == "rate limited"));
    assert!(matches!(&p.status, Some(Status::Error(m)) if m.contains("rate limited")));
}

#[test]
fn inserting_sql_never_executes_it() {
    let (mut p, tab) = ai_ready();
    p.ai.input = "q".into();
    p.ai_ask(AiMode::Generate);
    let id = only_ask(&mut p).id;
    p.handle(Event::AiFinished {
        id,
        result: Ok(reply("```sql\nDELETE FROM t\n```", Some("DELETE FROM t"))),
    });

    p.ai_insert_sql(false);
    assert_eq!(
        p.selected_tab().map(|t| t.text.as_str()),
        Some("DELETE FROM t")
    );
    p.tab_mut(tab).expect("tab").text = "select 1".into();
    p.ai_insert_sql(false);
    assert_eq!(
        p.selected_tab().map(|t| t.text.as_str()),
        Some("select 1\n\nDELETE FROM t"),
        "appended"
    );
    p.ai_insert_sql(true);
    assert_eq!(
        p.selected_tab().map(|t| t.text.as_str()),
        Some("DELETE FROM t"),
        "replaced"
    );

    let cmds = p.take_commands();
    assert!(
        !cmds.iter().any(|c| matches!(c, Command::Execute { .. })),
        "{cmds:?}"
    );
    assert!(matches!(
        p.selected_tab().map(|t| &t.state),
        Some(TabState::Idle)
    ));
}

#[test]
fn inserting_does_nothing_without_sql_in_the_reply() {
    let (mut p, tab) = ai_ready();
    p.tab_mut(tab).expect("tab").text = "keep".into();
    p.ai.input = "q".into();
    p.ai_ask(AiMode::Generate);
    let id = only_ask(&mut p).id;
    p.handle(Event::AiFinished {
        id,
        result: Ok(reply("just words", None)),
    });
    p.ai_insert_sql(true);
    assert_eq!(p.selected_tab().map(|t| t.text.as_str()), Some("keep"));
}

#[test]
fn chat_keeps_history_across_turns_and_can_be_cleared() {
    let (mut p, _) = ai_ready();
    p.ai.input = "what tables exist?".into();
    p.ai_ask(AiMode::Chat);
    let first = only_ask(&mut p);
    assert!(matches!(&first.task, AiTask::Chat { history, .. } if history.is_empty()));
    p.handle(Event::AiFinished {
        id: first.id,
        result: Ok(reply("customers", None)),
    });
    assert_eq!(p.ai.chat.len(), 2);

    p.ai.input = "and columns?".into();
    p.ai_ask(AiMode::Chat);
    let second = only_ask(&mut p);
    assert!(matches!(&second.task, AiTask::Chat { history, question }
        if history.len() == 2 && question == "and columns?"));
    p.handle(Event::AiFinished {
        id: second.id,
        result: Ok(reply("id, name", None)),
    });
    assert_eq!(p.ai.chat.len(), 4);
    p.ai.clear_chat();
    assert!(p.ai.chat.is_empty());
}

#[test]
fn non_chat_replies_do_not_enter_the_chat_history() {
    let (mut p, _) = ai_ready();
    p.ai.input = "q".into();
    p.ai_ask(AiMode::Generate);
    let id = only_ask(&mut p).id;
    p.handle(Event::AiFinished {
        id,
        result: Ok(reply("x", None)),
    });
    assert!(p.ai.chat.is_empty());
}

#[test]
fn preview_builds_the_same_request_without_starting_a_run() {
    let (mut p, tab) = ai_ready();
    p.tab_mut(tab).expect("tab").text = "select 1".into();
    p.ai_preview(AiMode::Explain);
    assert!(matches!(
        p.take_commands().as_slice(),
        [Command::AiPreview(_)]
    ));
    assert!(!p.ai.is_streaming() && p.ai.run.is_none());
}

#[test]
fn choosing_a_provider_resets_the_model_lists_models_and_saves() {
    let (mut p, _) = ai_ready();
    p.ai_select_provider(ProviderId::new("cloud"));
    assert_eq!(p.ai.settings.model, None);
    assert!(matches!(
        p.ai.provider(&ProviderId::new("cloud")).map(|s| &s.models),
        Some(ModelsState::Loading)
    ));
    let cmds = p.take_commands();
    assert!(matches!(cmds[0], Command::ListModels(_)));
    assert!(matches!(cmds[1], Command::LoadApiKeyStatus(_)));
    assert!(
        matches!(&cmds[2], Command::SaveAiSettings(s) if s.provider == Some(ProviderId::new("cloud")) && s.model.is_none())
    );
    p.ai_select_provider(ProviderId::new("cloud")); // same again: nothing to do
    assert!(p.take_commands().is_empty());

    p.handle(Event::Models {
        provider: ProviderId::new("cloud"),
        result: Ok(vec![ModelInfo {
            id: ModelId::new("big"),
            display_name: "Big".into(),
        }]),
    });
    assert!(
        matches!(p.ai.provider(&ProviderId::new("cloud")).map(|s| &s.models), Some(ModelsState::Ready(m)) if m.len() == 1)
    );
    p.ai_select_model(ModelId::new("big"));
    assert!(
        matches!(&p.take_commands()[0], Command::SaveAiSettings(s) if s.model == Some(ModelId::new("big")))
    );
}

#[test]
fn the_api_key_leaves_the_ui_state_the_moment_it_is_saved() {
    let (mut p, _) = ai_ready();
    p.ai_select_provider(ProviderId::new("cloud"));
    p.take_commands();
    p.ai.api_key_input = "   ".into();
    p.ai_save_key();
    assert!(p.take_commands().is_empty(), "blank input is ignored");

    p.ai.api_key_input = " sk-secret ".into();
    p.ai_save_key();
    assert!(p.ai.api_key_input.is_empty());
    let cmds = p.take_commands();
    assert!(
        matches!(&cmds[0], Command::SaveApiKey { provider, .. } if provider.as_str() == "cloud")
    );
    assert!(
        !format!("{cmds:?}").contains("sk-secret"),
        "commands never print the key"
    );

    p.handle(Event::ApiKeyStatus {
        provider: ProviderId::new("cloud"),
        set: Some(true),
    });
    assert_eq!(
        p.ai.provider(&ProviderId::new("cloud"))
            .and_then(|s| s.key_set),
        Some(true)
    );
    p.ai_clear_key();
    assert!(matches!(
        p.take_commands().as_slice(),
        [Command::ClearApiKey(_)]
    ));
}

#[test]
fn notices_reach_the_status_bar() {
    let (mut p, _) = ai_ready();
    p.handle(Event::Notice(Ok("saved".into())));
    assert_eq!(p.status, Some(Status::Info("saved".into())));
    p.handle(Event::Notice(Err("nope".into())));
    assert!(matches!(p.status, Some(Status::Error(m)) if m == "nope"));
}

#[test]
fn read_only_follows_the_connection_profile() {
    let mut p = Presenter::new(vec![], vec![]);
    let mut ro = profile();
    ro.set_read_only(true);
    let rw = profile();
    let (ro_id, rw_id) = (ro.id, rw.id);
    p.handle(Event::Connections(Ok(vec![ro, rw])));
    assert!(p.is_read_only(ro_id) && !p.is_read_only(rw_id));
    assert!(!p.is_read_only(ConnectionId::new()));
}
