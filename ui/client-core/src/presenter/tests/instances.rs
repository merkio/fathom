use super::*;

#[test]
fn connecting_loads_the_saved_explorer_choice() {
    let mut p = presenter();
    let profile = profile();
    let id = profile.id;
    p.handle(Event::Connections(Ok(vec![profile])));
    p.connect(id);
    p.take_commands();
    p.handle(Event::Connected {
        connection: id,
        result: Ok(SessionId(1)),
    });
    assert!(
        p.take_commands()
            .iter()
            .any(|c| matches!(c, Command::LoadVisibility(c) if *c == id))
    );
}

#[test]
fn without_a_saved_choice_every_database_is_shown_and_ticked() {
    let (mut p, id) = instances_ready();
    assert!(p.is_database_visible(id, "audit"));
    assert_eq!(p.shown_databases(id), Some((3, 3)));
    p.open_instances(None);
    let state = p.instances.clone().expect("dialog open");
    assert_eq!(state.selected, Some(id));
    assert_eq!(state.checked.len(), 3);
    let rows = p.visible_database_rows();
    assert_eq!(rows[0].name, "commerce");
    assert_eq!(rows[0].tables, 2);
}

#[test]
fn saving_keeps_server_order_hides_the_rest_and_closes_the_dialog() {
    let (mut p, id) = instances_ready();
    p.open_instances(Some(id));
    p.toggle_database("audit");
    p.save_visibility();
    assert!(p.instances.is_none());
    assert!(!p.is_database_visible(id, "audit"));
    assert!(p.is_database_visible(id, "analytics"));
    assert_eq!(p.shown_databases(id), Some((2, 3)));
    assert!(matches!(
        p.take_commands().as_slice(),
        [Command::SaveVisibility { connection, visible }]
            if *connection == id && visible == &["commerce", "analytics"]
    ));
}

#[test]
fn the_search_box_filters_the_checklist_and_select_all_follows_it() {
    let (mut p, id) = instances_ready();
    p.open_instances(Some(id));
    for name in ["commerce", "analytics", "audit"] {
        p.toggle_database(name); // untick everything
    }
    assert!(p.instances.as_ref().is_some_and(|s| s.checked.is_empty()));
    if let Some(state) = p.instances.as_mut() {
        state.search = "AN".into();
    }
    let names: Vec<_> = p
        .visible_database_rows()
        .into_iter()
        .map(|d| d.name)
        .collect();
    assert_eq!(names, ["analytics"]);
    p.select_all_databases();
    assert_eq!(
        p.instances
            .as_ref()
            .map(|s| s.checked.iter().cloned().collect::<Vec<_>>()),
        Some(vec!["analytics".to_owned()])
    );
}

#[test]
fn choosing_nothing_is_saved_as_an_empty_choice() {
    let (mut p, id) = instances_ready();
    p.open_instances(Some(id));
    for name in ["commerce", "analytics", "audit"] {
        p.toggle_database(name);
    }
    p.save_visibility();
    assert_eq!(p.shown_databases(id), Some((0, 3)));
}

#[test]
fn loaded_choices_replace_and_clear_local_state() {
    let (mut p, id) = instances_ready();
    p.handle(Event::Visibility {
        connection: id,
        result: Ok(Some(vec!["audit".into()])),
    });
    assert!(!p.is_database_visible(id, "commerce"));
    p.handle(Event::Visibility {
        connection: id,
        result: Ok(None),
    });
    assert!(p.is_database_visible(id, "commerce"));
    p.handle(Event::Visibility {
        connection: id,
        result: Err("boom".into()),
    });
    assert!(matches!(&p.status, Some(Status::Error(m)) if m.contains("boom")));
}

#[test]
fn an_instance_that_is_not_connected_lists_no_databases_but_keeps_its_saved_choice() {
    let mut p = presenter();
    let profile = profile();
    let id = profile.id;
    p.handle(Event::Connections(Ok(vec![profile])));
    p.handle(Event::Visibility {
        connection: id,
        result: Ok(Some(vec!["kept".into()])),
    });
    p.open_instances(Some(id));
    assert!(p.visible_database_rows().is_empty());
    p.save_visibility();
    assert!(matches!(
        p.take_commands().as_slice(),
        [.., Command::SaveVisibility { visible, .. }] if visible == &["kept"]
    ));
}

#[test]
fn connect_and_choose_opens_the_dialog_once_the_new_instance_is_up() {
    let mut p = presenter();
    p.new_connection_form();
    if let Some(form) = p.form.as_mut() {
        form.name = "Reporting".into();
        form.driver_kind = "postgres".into();
        form.host = "reporting.internal".into();
        form.username = "analyst".into();
    }
    p.save_form_and_choose();
    let saved = p
        .take_commands()
        .into_iter()
        .find_map(|c| match c {
            Command::SaveConnection { profile, .. } => Some(profile),
            _ => None,
        })
        .expect("save command");
    let id = saved.id;
    p.handle(Event::Saved(Ok(saved.clone())));
    p.handle(Event::Connections(Ok(vec![saved])));
    assert!(
        p.take_commands()
            .iter()
            .any(|c| matches!(c, Command::Connect(c) if *c == id))
    );
    assert!(p.instances.is_none(), "not before it is connected");
    p.handle(Event::Connected {
        connection: id,
        result: Ok(SessionId(7)),
    });
    assert_eq!(p.instances.as_ref().and_then(|s| s.selected), Some(id));
}

#[test]
fn an_invalid_form_does_not_arm_connect_and_choose() {
    let mut p = presenter();
    p.new_connection_form();
    if let Some(form) = p.form.as_mut() {
        form.port = "not a port".into();
    }
    p.save_form_and_choose();
    assert!(p.take_commands().is_empty());
    // A later plain save must not connect by surprise.
    p.handle(Event::Saved(Ok(profile())));
    assert!(
        !p.take_commands()
            .iter()
            .any(|c| matches!(c, Command::Connect(_)))
    );
}

#[test]
fn title_matches_rank_above_description_only_matches() {
    let mut p = presenter();
    p.open_palette();
    p.set_palette_query("instances".into());
    let ranked = titles(&p);
    assert_eq!(ranked[0], "Database instances", "{ranked:?}");
    assert!(
        ranked.contains(&"Explorer".to_owned()),
        "still listed, after the title match"
    );
    // Within the same rank the original order is kept.
    p.set_palette_query("theme".into());
    assert_eq!(
        titles(&p),
        ["Theme: light", "Theme: dark", "Theme: follow the system"]
    );
}
