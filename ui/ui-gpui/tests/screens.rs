//! Renders every screen of the front end, in both themes and two window sizes, to PNG files for
//! looking at. Nothing is compared. It needs a GPU driver (software Vulkan is enough):
//!
//! ```sh
//! FATHOM_SCREENSHOTS=/tmp/screens cargo test -p ui-gpui --test screens
//! ```
#![allow(clippy::expect_used, clippy::unwrap_used)]

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod common;

fn main() {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    screens::run();
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    println!("screens: skipped; GPUI has no headless renderer on this platform");
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod screens {
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Duration;

    use application::usecases::{ThemePreference, UiPrefs};
    use client_core::{Event, SessionId};
    use domain::{ConnectionProfile, DriverKind, SavedQuery, SavedQueryId};
    use gpui_kit::HeadlessAppContext;

    use super::common::{self, Harness, Start};

    type Screen<'a> = Harness<'a, HeadlessAppContext>;

    fn saved(name: &str, text: &str) -> SavedQuery {
        SavedQuery {
            id: SavedQueryId::new(),
            name: name.into(),
            text: text.into(),
            connection: None,
            updated_at: std::time::UNIX_EPOCH,
        }
    }

    fn themed(h: &mut Screen<'_>, theme: ThemePreference, side_panel: bool) {
        h.event(Event::UiPrefs(Ok(UiPrefs {
            theme,
            side_panel,
            ..UiPrefs::default()
        })));
    }

    fn profiles() -> Vec<ConnectionProfile> {
        let mut lite = ConnectionProfile::new("Local notes", DriverKind::new("sqlite"), "local");
        lite.database = Some("/home/me/notes.db".into());
        let mut reporting = common::postgres("Reporting");
        reporting.set_read_only(true);
        vec![common::postgres("Warehouse"), reporting, lite]
    }

    /// Every screen of one theme and size; `shot` saves what is on the screen.
    fn tour(theme: ThemePreference, size: (f32, f32), shot: &dyn Fn(&mut Screen<'_>, &str)) {
        let start = || Start {
            size,
            ..Start::default()
        };
        let with = |f: &dyn Fn(&mut Screen<'_>)| {
            let mut cx = HeadlessAppContext::with_platform(
                gpui_kit::platform::current_platform(true).text_system(),
                Arc::new(ui_gpui::Assets),
                gpui_kit::platform::current_headless_renderer,
            );
            let mut h = Harness::start(&mut cx, start());
            f(&mut h);
        };

        // Nothing saved yet, then the form.
        with(&|h| {
            h.loaded(Vec::new());
            themed(h, theme, false);
            shot(h, "01-empty");
            h.click("add-first-instance");
            shot(h, "02-new-connection");
            h.click("tab-options");
            shot(h, "03-new-connection-options");
        });

        with(&|h| {
            let server = h.connected();
            let mut all = h.presenter(|p| p.connections.clone());
            all.extend(profiles().into_iter().skip(1));
            h.event(Event::Connections(Ok(all)));
            themed(h, theme, false);
            h.event(Event::SavedQueries(Ok(vec![
                saved("monthly revenue", "select sum(total) from orders"),
                saved("active customers", "select * from customers"),
            ])));
            h.type_text(
                "-- everything that can be shown\nSELECT id, name, plan\nFROM customers\n\
                 WHERE id > 0 AND plan <> 'none'\nORDER BY id",
            );
            h.key("escape");
            h.key("ctrl-enter");
            h.event(Event::QueryFinished {
                tab: server.tab,
                result: Ok(common::customers()),
            });
            shot(h, "04-results");
            h.double_click_on("Olivia");
            h.key("ctrl-a");
            h.type_text("Olive");
            h.key("enter");
            h.press_on("Select row 2");
            h.click("delete-rows");
            h.press_on("Select row 3");
            shot(h, "05-staged");
            h.click("review-changes");
            shot(h, "06-review");
            h.key("escape");
            h.click("database");
            shot(h, "07-database-menu");
            h.press_on("archive");
            shot(h, "08-switch-question");
            h.key("escape");
            h.click("discard-changes");
            h.right_click_on("Noah");
            shot(h, "09-cell-menu");
            h.press_on("View value");
            shot(h, "10-cell-viewer");
            h.key("escape");
            h.click("filter-rows");
            h.type_text("o");
            shot(h, "11-filter");
            h.click("open-palette");
            shot(h, "12-palette");
            h.type_text("cust");
            shot(h, "13-palette-search");
            h.key("escape");
            h.click("layout-menu");
            shot(h, "14-layout-menu");
            h.key("escape");
            h.click("manage-instances");
            shot(h, "15-instances");
            h.click("tab-instance");
            shot(h, "16-instance-connection");
            h.key("escape");
            h.click("save-query");
            shot(h, "17-save-query");
            h.key("escape");
            h.right_click_on("Reporting (read-only), postgres \u{00B7} Disconnected");
            shot(h, "18-explorer-menu");
            h.press_on("Delete");
            shot(h, "19-delete-connection");
            h.key("escape");
        });

        with(&|h| {
            let server = h.connected();
            themed(h, theme, true);
            h.event(Event::History {
                connection: server.id,
                result: Ok(vec![
                    history(
                        server.id,
                        "select * from customers where plan = 'pro'",
                        true,
                    ),
                    history(server.id, "select * from custmers", false),
                ]),
            });
            h.type_text("select count(");
            shot(h, "20-signature-and-history");
            h.key("escape");
            h.key("ctrl-a");
            h.type_text("select * from cus");
            shot(h, "21-completion");
            h.key("escape");
            h.key("ctrl-a");
            h.type_text("select nme from customers");
            shot(h, "22-underline");
            h.hover_on_editor(92.0, 14.0);
            std::thread::sleep(Duration::from_millis(400));
            h.advance(Duration::from_secs(1));
            shot(h, "23-underline-hover");
            h.key("ctrl-a");
            h.type_text("select * from missing");
            h.key("escape");
            h.key("ctrl-enter");
            h.event(Event::QueryFinished {
                tab: server.tab,
                result: Err("relation \"missing\" does not exist".into()),
            });
            shot(h, "24-error");
            h.event(Event::Schema {
                session: SessionId(1),
                result: Ok(common::shop()),
            });
        });

        with(&|h| {
            h.loaded(profiles());
            themed(h, theme, false);
            shot(h, "25-disconnected");
            let first = h.presenter(|p| p.connections[0].id);
            h.event(Event::Connected {
                connection: first,
                result: Err("could not connect: connection refused".into()),
            });
            shot(h, "27-failed-connection");
            h.window_update(|window, cx| {
                window.dispatch_action(Box::new(ui_gpui::actions::KeyboardShortcuts), cx);
            });
            h.advance(Duration::from_millis(400));
            shot(h, "26-shortcuts");
        });
    }

    fn history(
        connection: domain::ConnectionId,
        text: &str,
        succeeded: bool,
    ) -> application::ports::HistoryEntry {
        application::ports::HistoryEntry {
            connection_id: connection,
            text: text.into(),
            executed_at: std::time::UNIX_EPOCH,
            elapsed: Duration::from_millis(12),
            succeeded,
        }
    }

    pub fn run() {
        let Some(out) = std::env::var_os("FATHOM_SCREENSHOTS").map(PathBuf::from) else {
            println!("screens: set FATHOM_SCREENSHOTS to a folder to render them");
            return;
        };
        let only = std::env::var("FATHOM_SCREENS_ONLY").ok();
        std::fs::create_dir_all(&out).expect("output folder");
        for (name, theme) in [
            ("light", ThemePreference::Light),
            ("dark", ThemePreference::Dark),
        ] {
            for size in [(1280., 800.), (1920., 1080.)] {
                let prefix = format!("{name}-{}", size.0);
                if only
                    .as_ref()
                    .is_some_and(|o| !prefix.starts_with(o.as_str()))
                {
                    continue;
                }
                tour(theme, size, &|h, screen| {
                    // Dialogs and menus animate in.
                    std::thread::sleep(Duration::from_millis(350));
                    h.advance(Duration::from_millis(500));
                    h.draw();
                    h.draw();
                    let window = h.window;
                    let image = h.cx.capture_screenshot(window).expect("rendering");
                    image
                        .save(out.join(format!("{prefix}-{screen}.png")))
                        .expect("saved");
                });
                println!("rendered {prefix}");
            }
        }
    }
}
