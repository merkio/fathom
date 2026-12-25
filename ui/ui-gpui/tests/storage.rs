//! Storage connections and the `.sql` scripts saved to and opened from them.
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod common;

use application::ports::{Listing, StoredFile};
use application::usecases::HostInfo;
use client_core::presenter::{Dialog, SECRETS_IN_MEMORY};
use client_core::{Command, Event};
use common::{Harness, Start, destinations};
use gpui_kit::TestAppContext;
use secrecy::ExposeSecret as _;

#[gpui_kit::test]
fn a_storage_connection_is_deleted_only_after_the_question(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.loaded(Vec::new());
    h.event(destinations());
    h.click("storage-connections");
    assert_eq!(h.dialog(), Some(Dialog::Storage));
    assert!(h.shows("s3://archive"));

    // One from the file is only looked at and tested.
    h.press_on("Local exports, Local folder \u{00B7} fathom.toml");
    assert!(h.shows("fathom.toml (read-only)"));
    assert!(h.try_find("edit-storage").is_none() && h.try_find("delete-storage").is_none());
    h.click("test-storage");
    assert!(matches!(
        h.asked().as_slice(),
        [Command::TestDestination(name)] if name == "Local exports"
    ));
    h.event(Event::DestinationTested {
        name: "Local exports".into(),
        result: Err("the folder is gone".into()),
    });
    assert!(h.shows("the folder is gone"));

    h.press_on("Archive, Amazon S3");
    h.click("delete-storage");
    assert_eq!(h.dialog(), Some(Dialog::DeleteStorage));
    assert!(h.shows(
        "Delete the storage connection `Archive` and its saved keys? The files stored there are \
         not touched."
    ));
    assert!(h.asked().is_empty(), "asked first");
    h.click("keep-storage");
    assert_eq!(h.dialog(), Some(Dialog::Storage));
    assert!(h.asked().is_empty());

    // Escape takes back the question, then closes the dialog under it.
    h.click("delete-storage");
    h.key("escape");
    assert_eq!(h.dialog(), Some(Dialog::Storage));
    assert!(h.asked().is_empty());

    h.click("delete-storage");
    h.click("confirm-delete-storage");
    assert!(matches!(
        h.asked().as_slice(),
        [Command::DeleteStorage(name)] if name == "Archive"
    ));
    h.key("escape");
    assert_eq!(h.dialog(), None);
}

#[gpui_kit::test]
fn a_new_bucket_is_typed_in_tested_and_saved(cx: &mut TestAppContext) {
    let start = Start {
        host: Some(HostInfo {
            secrets_persist: false,
            ..HostInfo::default()
        }),
        ..Start::default()
    };
    let mut h = Harness::start(cx, start);
    h.loaded(Vec::new());
    h.event(destinations());
    h.click("storage-connections");
    h.press_on("+ Add Amazon S3 / S3-compatible");
    assert!(h.shows(SECRETS_IN_MEMORY), "said where keys are typed");
    // The name has the keyboard.
    h.type_text("Reports");
    h.press_on("Bucket");
    h.type_text("reports");
    h.press_on("Secret access key");
    h.type_text("s3cret");
    h.press_on("Server-side encryption: None");
    h.press_on("AES256");
    assert!(h.asked().is_empty(), "typing sends nothing");

    h.click("test-storage-form");
    let sent = h.asked();
    let [Command::TestStorageDraft(draft)] = sent.as_slice() else {
        panic!("{sent:?}");
    };
    assert_eq!(
        (draft.name.as_str(), draft.kind.as_str()),
        ("Reports", "s3")
    );
    assert_eq!(draft.settings["bucket"], "reports");
    assert_eq!(draft.settings["sse"], "AES256");
    assert_eq!(draft.secrets["secret_access_key"].expose_secret(), "s3cret");
    h.event(Event::DestinationTested {
        name: String::new(),
        result: Ok(()),
    });
    assert!(h.shows("Connected: a probe file was written and removed."));

    h.click("save-storage");
    assert!(matches!(h.asked().as_slice(), [Command::SaveStorage(_)]));
    h.event(Event::StorageSaved(Err("that name is taken".into())));
    assert!(h.shows("that name is taken"));
    h.click("save-storage");
    h.event(Event::StorageSaved(Ok(())));
    assert!(h.presenter(|p| p.storage_form.is_none()));
    h.click("close-storage");
    assert_eq!(h.dialog(), None);
}

#[gpui_kit::test]
fn a_script_is_saved_and_opened_without_being_run(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.connected();
    h.event(destinations());
    h.type_text("select 1");
    h.key("escape");
    h.press_on("Save to storage");
    assert_eq!(h.dialog(), Some(Dialog::Scripts));
    // The file name has the keyboard.
    h.type_text("one");
    h.press_on("Folder path");
    h.type_text("reports");
    h.key("enter");
    let sent = h.asked();
    let [
        Command::SaveScript {
            destination,
            folder,
            name,
            text,
        },
    ] = sent.as_slice()
    else {
        panic!("{sent:?}");
    };
    assert_eq!(
        (
            destination.as_str(),
            folder.as_str(),
            name.as_str(),
            text.as_str()
        ),
        ("Archive", "reports", "one", "select 1")
    );
    h.event(Event::ScriptSaved(
        Ok("s3://archive/reports/one.sql".into()),
    ));
    assert_eq!(h.dialog(), None);
    assert!(h.shows("Saved the script to s3://archive/reports/one.sql"));

    let tabs = h.presenter(|p| p.tabs.len());
    h.press_on("Open from storage");
    assert!(matches!(
        h.asked().as_slice(),
        [Command::ListScripts(d)] if d == "Archive"
    ));
    let file = |path: &str| StoredFile {
        path: path.into(),
        size: 1200,
        modified: None,
    };
    h.event(Event::Scripts {
        destination: "Archive".into(),
        result: Ok(Listing {
            files: vec![file("reports/one.sql"), file("old/two.sql")],
            truncated: false,
        }),
    });
    h.type_text("two");
    assert!(
        h.shows("old/two.sql") && !h.shows("reports/one.sql"),
        "filtered"
    );

    // Deleting a file asks first.
    h.press_on("Delete old/two.sql");
    assert!(h.shows("Delete `old/two.sql` from the storage?"));
    h.press_on("Keep file");
    assert!(h.asked().is_empty());
    h.press_on("Delete old/two.sql");
    h.press_on("Delete file");
    assert!(matches!(
        h.asked().as_slice(),
        [Command::DeleteScript { path, .. }] if path == "old/two.sql"
    ));

    h.press_on("old/two.sql");
    assert!(matches!(h.asked().as_slice(), [Command::OpenScript { .. }]));
    h.event(Event::ScriptOpened {
        destination: "Archive".into(),
        path: "old/two.sql".into(),
        result: Ok("drop table customers".into()),
    });
    assert_eq!(h.dialog(), None);
    assert_eq!(h.presenter(|p| p.tabs.len()), tabs + 1);
    assert_eq!(h.text(), "drop table customers");
    assert!(h.shows("Opened `old/two.sql`; it was not run."));
    assert!(
        !h.asked()
            .iter()
            .any(|c| matches!(c, Command::Execute { .. })),
        "a script is never run by opening it"
    );
}
