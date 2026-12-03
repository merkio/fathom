use super::*;

#[test]
fn nothing_is_ever_requested_while_inline_suggestions_are_off() {
    let (mut p, tab) = inline_ready(InlineSettings::default(), "SELECT * FROM ");
    let t0 = Instant::now();
    for i in 0..20u64 {
        p.inline_tick(t0 + T(i * 300), tab, 14, true, false);
    }
    assert!(inline_cmds(&mut p).is_empty());

    // Provider chosen but the switch is still off.
    let off = InlineSettings {
        enabled: false,
        ..inline_on()
    };
    p.handle(Event::InlineSettings(Ok(off)));
    p.take_commands();
    for i in 0..20u64 {
        p.inline_tick(t0 + T(i * 300), tab, 14, true, false);
    }
    assert!(inline_cmds(&mut p).is_empty());
}

#[test]
fn enabled_without_a_provider_or_model_sends_nothing() {
    let (mut p, tab) = inline_ready(
        InlineSettings {
            enabled: true,
            provider: None,
            model: None,
        },
        "SELECT * FROM ",
    );
    let t0 = Instant::now();
    p.inline_tick(t0, tab, 14, true, false);
    p.inline_tick(t0 + T(1000), tab, 14, true, false);
    assert!(inline_cmds(&mut p).is_empty());
}

#[test]
fn a_request_follows_the_quiet_period_and_carries_the_editor_state() {
    let (mut p, tab) = inline_ready(inline_on(), "SELECT * FROM ");
    let t0 = Instant::now();
    assert_eq!(p.inline_tick(t0, tab, 14, true, false), Some(T(400)));
    assert!(inline_cmds(&mut p).is_empty());
    assert_eq!(
        p.inline_tick(t0 + T(100), tab, 14, true, false),
        Some(T(300))
    );

    p.inline_tick(t0 + T(400), tab, 14, true, false);
    let cmds = inline_cmds(&mut p);
    assert!(
        matches!(&cmds[..], [Command::InlineSuggest { session, text, cursor, .. }]
        if *session == SessionId(1) && text == "SELECT * FROM " && *cursor == 14),
        "{cmds:?}"
    );
}

#[test]
fn typing_cancels_the_running_request_and_hides_the_ghost() {
    let (mut p, tab) = inline_ready(inline_on(), "SELECT * FROM ");
    let t0 = Instant::now();
    p.inline_tick(t0, tab, 14, true, false);
    p.inline_tick(t0 + T(400), tab, 14, true, false);
    let Some(Command::InlineSuggest { id, .. }) = inline_cmds(&mut p).pop() else {
        panic!("request")
    };
    p.handle(Event::InlineText {
        id,
        completion: completion("customers", None),
    });
    assert!(p.inline_ghost(tab, 14).is_some());

    p.tab_mut(tab).expect("tab").text = "SELECT * FROM c".into();
    p.inline_tick(t0 + T(500), tab, 15, true, false);
    assert!(matches!(inline_cmds(&mut p).as_slice(), [Command::InlineCancel(c)] if *c == id));
    assert!(p.inline_ghost(tab, 15).is_none() && p.inline_ghost(tab, 14).is_none());
}

#[test]
fn a_late_answer_for_a_stale_request_is_dropped() {
    let (mut p, tab) = inline_ready(inline_on(), "SELECT * FROM ");
    let t0 = Instant::now();
    p.inline_tick(t0, tab, 14, true, false);
    p.inline_tick(t0 + T(400), tab, 14, true, false);
    let Some(Command::InlineSuggest { id, .. }) = inline_cmds(&mut p).pop() else {
        panic!("request")
    };
    p.tab_mut(tab).expect("tab").text = "SELECT * FROM x".into();
    p.inline_tick(t0 + T(450), tab, 15, true, false);

    p.handle(Event::InlineText {
        id,
        completion: completion("late", None),
    });
    assert!(p.inline_ghost(tab, 15).is_none());
}

#[test]
fn the_connection_override_wins_over_the_global_switch() {
    let (mut p, tab) = inline_ready(inline_on(), "SELECT * FROM ");
    let connection = p.open[0].connection;
    let t0 = Instant::now();

    p.connections[0].set_inline_ai(Some(false));
    assert!(!p.inline_enabled_for(connection));
    p.inline_tick(t0, tab, 14, true, false);
    p.inline_tick(t0 + T(1000), tab, 14, true, false);
    assert!(
        inline_cmds(&mut p).is_empty(),
        "a connection that opted out sends nothing"
    );

    let off = InlineSettings {
        enabled: false,
        ..inline_on()
    };
    p.handle(Event::InlineSettings(Ok(off)));
    p.connections[0].set_inline_ai(Some(true));
    assert!(p.inline_enabled_for(connection));
    p.inline_tick(t0 + T(2000), tab, 14, true, false);
    p.inline_tick(t0 + T(2400), tab, 14, true, false);
    assert_eq!(inline_cmds(&mut p).len(), 1);
}

#[test]
fn an_open_completion_popup_or_lost_focus_suppresses_inline_requests() {
    let (mut p, tab) = inline_ready(inline_on(), "SELECT * FROM ");
    let t0 = Instant::now();
    for i in 0..5u64 {
        p.inline_tick(t0 + T(i * 500), tab, 14, true, true); // popup open
        p.inline_tick(t0 + T(i * 500), tab, 14, false, false); // not focused
    }
    assert!(inline_cmds(&mut p).is_empty());
}

#[test]
fn opening_the_popup_cancels_a_running_request() {
    let (mut p, tab) = inline_ready(inline_on(), "SELECT * FROM ");
    let t0 = Instant::now();
    p.inline_tick(t0, tab, 14, true, false);
    p.inline_tick(t0 + T(400), tab, 14, true, false);
    let Some(Command::InlineSuggest { id, .. }) = inline_cmds(&mut p).pop() else {
        panic!("request")
    };
    p.inline_tick(t0 + T(450), tab, 14, true, true);
    assert!(matches!(inline_cmds(&mut p).as_slice(), [Command::InlineCancel(c)] if *c == id));
}

#[test]
fn text_after_the_cursor_on_the_same_line_means_no_suggestion() {
    let (mut p, tab) = inline_ready(inline_on(), "SELECT  FROM t");
    let t0 = Instant::now();
    p.inline_tick(t0, tab, 7, true, false);
    p.inline_tick(t0 + T(1000), tab, 7, true, false);
    assert!(inline_cmds(&mut p).is_empty());
}

#[test]
fn accepting_inserts_the_ghost_text_and_never_runs_anything() {
    let (mut p, tab) = inline_ready(inline_on(), "SELECT * FROM ");
    let t0 = Instant::now();
    p.inline_tick(t0, tab, 14, true, false);
    p.inline_tick(t0 + T(400), tab, 14, true, false);
    let Some(Command::InlineSuggest { id, .. }) = inline_cmds(&mut p).pop() else {
        panic!("request")
    };
    p.handle(Event::InlineText {
        id,
        completion: completion("customers", Some(StatementKind::Read)),
    });

    assert_eq!(
        p.inline_ghost(tab, 14).and_then(|g| g.safety),
        Some(StatementKind::Read)
    );
    assert_eq!(
        p.inline_accept(tab, 13),
        None,
        "only at the position it was made for"
    );
    assert_eq!(p.inline_accept(tab, 14), Some(23));
    assert_eq!(
        p.selected_tab().map(|t| t.text.as_str()),
        Some("SELECT * FROM customers")
    );
    assert_eq!(p.inline_accept(tab, 23), None, "the ghost is consumed");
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
fn the_switch_saves_and_turning_it_off_cancels_what_is_running() {
    let (mut p, tab) = inline_ready(inline_on(), "SELECT * FROM ");
    let t0 = Instant::now();
    p.inline_tick(t0, tab, 14, true, false);
    p.inline_tick(t0 + T(400), tab, 14, true, false);
    let Some(Command::InlineSuggest { id, .. }) = inline_cmds(&mut p).pop() else {
        panic!("request")
    };

    p.inline_set_enabled(false);
    let cmds = p.take_commands();
    assert!(matches!(&cmds[0], Command::InlineCancel(c) if *c == id));
    assert!(matches!(&cmds[1], Command::SaveInlineSettings(s) if !s.enabled));
    assert!(p.inline_ghost(tab, 14).is_none());

    p.inline_set_enabled(true);
    assert!(matches!(&p.take_commands()[0], Command::SaveInlineSettings(s) if s.enabled));
}

#[test]
fn choosing_the_inline_provider_resets_the_model_and_lists_models() {
    let (mut p, _) = inline_ready(inline_on(), "");
    p.inline_select_provider(ProviderId::new("cloud"));
    assert_eq!(p.inline.settings.model, None);
    assert!(p.inline.settings.enabled, "the switch is untouched");
    let cmds = p.take_commands();
    assert!(matches!(&cmds[0], Command::ListModels(id) if id.as_str() == "cloud"));
    assert!(
        matches!(&cmds[1], Command::SaveInlineSettings(s) if s.provider == Some(ProviderId::new("cloud")))
    );
    p.inline_select_provider(ProviderId::new("cloud"));
    assert!(
        p.take_commands().is_empty(),
        "same provider again: nothing to do"
    );
    p.inline_select_model(ModelId::new("big"));
    assert!(
        matches!(&p.take_commands()[0], Command::SaveInlineSettings(s) if s.model == Some(ModelId::new("big")) && s.enabled)
    );
}

#[test]
fn loaded_inline_settings_trigger_a_model_listing_and_errors_are_reported() {
    let (mut p, _) = ai_ready();
    p.handle(Event::InlineSettings(Ok(inline_on())));
    assert!(
        matches!(p.take_commands().as_slice(), [Command::ListModels(id)] if id.as_str() == "local")
    );
    p.handle(Event::InlineSettings(Err("disk".into())));
    assert!(matches!(&p.status, Some(Status::Error(m)) if m.contains("disk")));
}
