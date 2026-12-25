//! Adding, testing, editing and deleting connections; declared ones; what a host says.
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod common;

use application::usecases::HostInfo;
use client_core::presenter::Dialog;
use client_core::{Command, Event, SessionId};
use common::{Harness, Start, postgres};
use domain::{ConnectionProfile, DriverKind};
use gpui_kit::TestAppContext;
use secrecy::ExposeSecret as _;

#[gpui_kit::test]
fn the_form_sends_what_was_typed_and_nothing_before(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.loaded(Vec::new());
    assert!(h.shows("No instances yet."));
    h.click("add-first-instance");
    assert_eq!(h.dialog(), Some(Dialog::ConnectionForm));
    // The name has the keyboard.
    h.type_text("Analytics");
    h.press_on("Port");
    h.type_text("6432");
    h.press_on("Username");
    h.type_text("reader");
    h.press_on("Password");
    h.type_text("hunter2");
    h.click("read-only");
    assert!(h.sent().is_empty(), "filling the form sends nothing");

    h.click("test-connection");
    let sent = h.sent();
    let [Command::TestConnection { profile, password }] = sent.as_slice() else {
        panic!("{sent:?}");
    };
    assert_eq!(profile.name, "Analytics");
    assert_eq!(
        (profile.host.as_str(), profile.port),
        ("localhost", Some(6432))
    );
    assert_eq!(profile.username, "reader");
    assert!(profile.read_only());
    assert_eq!(
        password.as_ref().map(|p| p.expose_secret().to_owned()),
        Some("hunter2".to_owned())
    );
    h.event(Event::TestFinished(Ok(())));
    assert!(h.shows("Connection successful"));

    h.click("connect-and-choose");
    let sent = h.sent();
    let [Command::SaveConnection { profile, password }] = sent.as_slice() else {
        panic!("{sent:?}");
    };
    assert!(password.is_some());
    let saved = profile.clone();
    h.event(Event::Saved(Ok(saved.clone())));
    assert_eq!(h.dialog(), None, "a saved form closes");
    let sent = h.sent();
    assert!(
        sent.iter()
            .any(|c| matches!(c, Command::Connect(id) if *id == saved.id)),
        "{sent:?}"
    );
    // Once connected, the databases to show are asked for.
    h.event(Event::Connections(Ok(vec![saved.clone()])));
    h.event(Event::Connected {
        connection: saved.id,
        result: Ok(SessionId(1)),
    });
    assert_eq!(h.dialog(), Some(Dialog::Instances));
}

#[gpui_kit::test]
fn enter_submits_escape_cancels_and_mistakes_are_said(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.loaded(Vec::new());
    h.click("add-instance");
    h.press_on("Port");
    h.type_text("many");
    h.key("enter");
    assert!(h.sent().is_empty());
    assert!(h.shows("`many` is not a valid port"));
    assert_eq!(h.dialog(), Some(Dialog::ConnectionForm));
    h.key("escape");
    assert_eq!(h.dialog(), None);
    assert!(!h.shows("Instance name"));
}

#[gpui_kit::test]
fn a_connection_is_edited_and_deleted_only_after_the_question(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let profile = postgres("Warehouse");
    let id = profile.id;
    h.loaded(vec![profile]);

    h.press_on("Actions for Warehouse");
    h.press_on("Edit...");
    assert_eq!(h.dialog(), Some(Dialog::ConnectionForm));
    h.key("end");
    h.type_text(" 2");
    h.click("save-connection");
    let sent = h.sent();
    let [Command::SaveConnection { profile, password }] = sent.as_slice() else {
        panic!("{sent:?}");
    };
    assert_eq!((profile.id, profile.name.as_str()), (id, "Warehouse 2"));
    assert!(password.is_none(), "an empty password keeps the stored one");
    h.event(Event::Saved(Ok(profile.clone())));
    h.sent();
    h.event(Event::Connections(Ok(vec![profile.clone()])));

    h.press_on("Actions for Warehouse 2");
    h.press_on("Delete");
    assert_eq!(h.dialog(), Some(Dialog::DeleteConnection));
    assert!(h.sent().is_empty());
    h.click("keep-connection");
    assert!(h.sent().is_empty() && h.dialog().is_none());

    h.press_on("Actions for Warehouse 2");
    h.press_on("Delete");
    h.key("escape");
    assert!(h.sent().is_empty() && h.dialog().is_none());

    h.press_on("Actions for Warehouse 2");
    h.press_on("Delete");
    h.click("delete-connection");
    let sent = h.sent();
    assert!(
        matches!(sent.as_slice(), [Command::DeleteConnection(d)] if *d == id),
        "{sent:?}"
    );
}

#[gpui_kit::test]
fn declared_connections_are_read_only_here_and_their_mistakes_explained(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let mut declared = ConnectionProfile::new("From file", DriverKind::new("postgres"), "db");
    declared.options.insert("declared".into(), "true".into());
    h.loaded(vec![declared]);
    h.event(Event::ConnectionProblems(vec![
        "`Broken`: there is no `oracle` driver".into(),
    ]));
    assert!(h.shows("`Broken`: there is no `oracle` driver"));
    h.press_on("Actions for From file");
    assert!(h.shows("Declared in fathom.toml"));
    assert!(!h.shows("Edit...") && !h.shows("Delete"));
    assert!(h.shows("Connect"));
}

#[gpui_kit::test]
fn a_machine_without_a_keychain_says_so_beside_the_password(cx: &mut TestAppContext) {
    let start = Start {
        host: Some(HostInfo {
            secrets_persist: false,
            ..HostInfo::default()
        }),
        ..Start::default()
    };
    let mut h = Harness::start(cx, start);
    h.loaded(Vec::new());
    h.click("add-instance");
    assert!(h.shows(client_core::presenter::SECRETS_IN_MEMORY));
}
