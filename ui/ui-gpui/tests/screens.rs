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

    use application::llm::{SafetyReport, StatementKind};
    use application::ports::{BackupRecord, Listing, ModelInfo, StoredFile};
    use application::usecases::{
        AiSettings, AssistReply, BackupEntry, BackupList, BackupOptions, HostInfo,
        InlineCompletion, InlineSettings, PromptPreview, RestoreCheck, ThemePreference, UiPrefs,
    };
    use client_core::presenter::Dialog;
    use client_core::{Command, Event, ExportOutcome, SessionId};
    use domain::{
        BackupCapabilities, BackupContent, ChatMessage, ConnectionProfile, DriverKind, DumpFormat,
        Manifest, ModelId, ProviderId, SavedQuery, SavedQueryId, TableName,
    };
    use gpui_kit::HeadlessAppContext;
    use sql_tools::{Suggestion, SuggestionKind, SuggestionSource};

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
            let mut cx = context();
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
            h.press_on_leftmost("Delete");
            assert_eq!(h.dialog(), Some(Dialog::DeleteConnection));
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
            shot(h, "25-start-screen");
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

    fn ai_start(size: (f32, f32)) -> Start {
        Start {
            size,
            providers: vec![("ollama", false), ("openai", true)],
            host: Some(HostInfo {
                secrets_persist: false,
                ..HostInfo::default()
            }),
            ..Start::default()
        }
    }

    fn manifest(database: &str) -> Manifest {
        Manifest {
            format_version: 1,
            engine: "postgres".into(),
            server_version: "18.4".into(),
            tool_version: None,
            fathom_version: "0".into(),
            database: database.into(),
            content: BackupContent::Full,
            tables: Vec::new(),
            created_at: "2026-01-12T02:00:00Z".into(),
            dump_format: "custom".into(),
            data_file: "dump".into(),
            size: 48_200_000,
            sha256: String::new(),
            properties: Default::default(),
            warnings: Vec::new(),
        }
    }

    /// Storage, exports, jobs, scripts, backups, the assistant and the settings.
    fn features(theme: ThemePreference, size: (f32, f32), shot: &dyn Fn(&mut Screen<'_>, &str)) {
        let mut cx = context();
        let mut h = Harness::start(&mut cx, ai_start(size));
        let h = &mut h;
        let server = h.connected();
        themed(h, theme, false);
        h.event(common::destinations());
        h.type_text("select id, name, plan from customers");
        h.key("escape");
        h.key("ctrl-enter");
        h.event(Event::QueryFinished {
            tab: server.tab,
            result: Ok(common::customers()),
        });
        h.press_on("Columns of customers");
        shot(h, "30-columns");
        h.command_click_on("customers");
        h.command_click_on("orders");
        shot(h, "31-picked-tables");
        h.right_click_on("orders, selected for export");
        shot(h, "32-table-menu");
        h.press_on("Export 2 tables...");
        shot(h, "33-export-tables");
        closed(h, "close-export");
        h.press_on("Export...");
        shot(h, "34-export");
        h.click("start-export");
        let job = |h: &mut Screen<'_>| h.presenter(|p| p.jobs.last().map(|j| j.id)).unwrap();
        let first = job(h);
        h.event(Event::ExportStarted {
            job: first,
            holds_session: true,
        });
        h.event(Event::ExportProgress {
            job: first,
            rows: 120_000,
            bytes: 9_400_000,
        });
        shot(h, "35-export-progress");
        closed(h, "export-in-background");
        h.press_on("Export...");
        h.press_on("JSON");
        h.click("start-export");
        let second = job(h);
        h.event(Event::ExportFinished {
            job: second,
            outcome: ExportOutcome::Failed("the bucket does not exist".into()),
        });
        shot(h, "36-export-failed");
        closed(h, "close-export");
        h.press_on("1 running");
        shot(h, "37-jobs");
        closed(h, "close-jobs");

        h.press_on("Save to storage");
        h.type_text("monthly");
        shot(h, "38-script-save");
        closed(h, "close-scripts");
        h.press_on("Open from storage");
        let file = |path: &str, size| StoredFile {
            path: path.into(),
            size,
            modified: None,
        };
        h.event(Event::Scripts {
            destination: "Archive".into(),
            result: Ok(Listing {
                files: vec![
                    file("reports/monthly revenue.sql", 1800),
                    file("reports/churn.sql", 420),
                    file("cleanup/old sessions.sql", 96),
                ],
                truncated: false,
            }),
        });
        h.press_on("Delete reports/churn.sql");
        shot(h, "39-script-open");
        closed(h, "close-scripts");

        h.click("storage-connections");
        shot(h, "40-storage");
        h.press_on("Archive, Amazon S3");
        h.click("delete-storage");
        shot(h, "41-delete-storage");
        h.click("keep-storage");
        h.press_on("+ Add Amazon S3 / S3-compatible");
        h.type_text("Reports");
        shot(h, "42-storage-form");
        h.click("cancel-storage-form");
        closed(h, "close-storage");

        h.press_on("Actions for Warehouse");
        shot(h, "43-instance-menu");
        h.press_on("Back up...");
        h.event(Event::BackupOptions {
            connection: server.id,
            database: "shop".into(),
            result: Ok(BackupOptions {
                capabilities: BackupCapabilities {
                    contents: BackupContent::ALL.to_vec(),
                    choose_tables: true,
                    formats: vec![
                        DumpFormat::new("custom", "Custom (pg_restore)", "dump", false),
                        DumpFormat::new("plain", "Plain SQL", "dump.sql", true),
                    ],
                    restore_owners: true,
                    notes: vec!["Roles and tablespaces are not part of a backup.".into()],
                },
                tables: ["customers", "orders", "payments"]
                    .map(|name| TableName {
                        schema: "public".into(),
                        name: name.into(),
                    })
                    .to_vec(),
            }),
        });
        h.press_on("Only chosen tables");
        h.press_on("public.orders");
        shot(h, "44-backup");
        closed(h, "cancel-backup");

        h.press_on("Actions for Warehouse");
        h.press_on("Restore a backup...");
        h.event(Event::Backups {
            destination: "Archive".into(),
            result: Ok(BackupList {
                entries: vec![
                    BackupEntry {
                        path: "warehouse/shop/1".into(),
                        manifest: Ok(manifest("shop")),
                    },
                    BackupEntry {
                        path: "warehouse/archive/2".into(),
                        manifest: Ok(manifest("archive")),
                    },
                    BackupEntry {
                        path: "warehouse/shop/3".into(),
                        manifest: Err("the data file is missing".into()),
                    },
                ],
                truncated: false,
            }),
        });
        h.press_on("2026-01-12T02:00:00Z   shop   postgres 18.4   Schema and data   48.2 MB");
        shot(h, "45-restore");
        h.press_on("An existing database");
        h.press_on("Database name");
        h.key("ctrl-a");
        h.type_text("shop");
        h.click("review-restore");
        let request = h
            .sent()
            .into_iter()
            .find_map(|c| match c {
                Command::CheckRestore(r) => Some(r),
                _ => None,
            })
            .expect("review");
        h.event(Event::RestoreChecked {
            request,
            result: Ok(Box::new(RestoreCheck {
                manifest: manifest("shop"),
                confirm: Some("shop".into()),
                refusal: None,
                warnings: vec![
                    "`shop` has 3 tables; objects with the same names are replaced.".into(),
                ],
                can_restore_owners: true,
            })),
        });
        shot(h, "46-restore-review");
        h.click("delete-backup");
        shot(h, "47-restore-delete");
        h.key("escape");
        closed(h, "close-restore");

        h.click("open-palette");
        h.type_text("backup history");
        h.key("enter");
        h.event(Event::BackupHistory(Ok(vec![
            BackupRecord {
                connection_id: server.id,
                database: "shop".into(),
                engine: "postgres".into(),
                destination: "Archive".into(),
                path: "warehouse/shop/2026-01-12T02-00-00Z".into(),
                content: BackupContent::Full,
                started_at: std::time::SystemTime::now(),
                size: 48_200_000,
                error: None,
            },
            BackupRecord {
                connection_id: server.id,
                database: "archive".into(),
                engine: "postgres".into(),
                destination: "Archive".into(),
                path: String::new(),
                content: BackupContent::Full,
                started_at: std::time::UNIX_EPOCH,
                size: 0,
                error: Some("pg_dump was not found; set it in [backup.tools]".into()),
            },
        ])));
        shot(h, "48-backup-history");
        closed(h, "close-history");

        // The assistant.
        h.key("ctrl-h");
        h.press_on("AI assistant");
        shot(h, "50-ai-not-set-up");
        h.event(Event::AiSettings(Ok(AiSettings {
            provider: Some(ProviderId::new("openai")),
            model: Some(ModelId::new("gpt")),
        })));
        h.event(Event::ApiKeyStatus {
            provider: ProviderId::new("openai"),
            set: Some(true),
        });
        h.event(Event::Models {
            provider: ProviderId::new("openai"),
            result: Ok(vec![ModelInfo {
                id: ModelId::new("gpt"),
                display_name: "GPT".into(),
            }]),
        });
        h.press_on("What you want");
        h.type_text("customers without orders");
        h.press_on(client_core::ai::SHARE_ROWS);
        shot(h, "51-ai-ask");
        h.click("ai-preview");
        h.event(Event::AiPreview(PromptPreview {
            provider: ProviderId::new("openai"),
            model: ModelId::new("gpt"),
            template: "generate/1".into(),
            system: "You write SQL for PostgreSQL. Only answer with one statement.".into(),
            messages: vec![ChatMessage::user(
                "Schema:\npublic.customers(id int4, name text, plan text)\n\nQuestion: \
                 customers without orders",
            )],
            includes_sample_rows: true,
            schema_tables_sent: 3,
            schema_tables_total: 3,
        }));
        shot(h, "52-ai-preview");
        closed(h, "close-preview");
        h.click("ai-ask");
        let id = h
            .sent()
            .into_iter()
            .find_map(|c| match c {
                Command::AiAsk(ask) => Some(ask.id),
                _ => None,
            })
            .expect("asked");
        h.event(Event::AiText {
            id,
            text: "This finds customers that no order refers to".into(),
        });
        shot(h, "53-ai-streaming");
        h.event(Event::AiFinished {
            id,
            result: Ok(AssistReply {
                text: String::new(),
                sql: Some(
                    "DELETE FROM customers c\nWHERE NOT EXISTS (\n  SELECT 1 FROM orders o\n  \
                     WHERE o.customer_id = c.id\n);"
                        .into(),
                ),
                explanation: "It removes the customers that no order refers to.".into(),
                safety: Some(SafetyReport {
                    statements: vec![StatementKind::Write],
                    parse_error: None,
                }),
                warning: Some("This statement changes data.".into()),
                usage: None,
            }),
        });
        shot(h, "54-ai-reply");
        h.scroll_on("Show what is sent", -900.0);
        h.press_on("Inline suggestions");
        h.scroll_on("Inline suggestions", -900.0);
        shot(h, "55-ai-inline-settings");

        h.press_on("Settings");
        shot(h, "56-settings");
        closed(h, "close-settings");

        h.event(Event::InlineSettings(Ok(InlineSettings {
            enabled: true,
            provider: Some(ProviderId::new("openai")),
            model: Some(ModelId::new("gpt")),
        })));
        h.press_on("SQL editor");
        h.key("ctrl-a");
        h.type_text("select name from customers ");
        h.key("escape");
        h.advance(Duration::from_millis(500));
        h.advance(Duration::from_millis(500));
        let id = h
            .sent()
            .into_iter()
            .find_map(|c| match c {
                Command::InlineSuggest { id, .. } => Some(id),
                _ => None,
            })
            .expect("asked inline");
        h.event(Event::InlineText {
            id,
            completion: InlineCompletion {
                suggestion: Suggestion {
                    range: 0..0,
                    text: "where plan = 'pro'\norder by name".into(),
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
            },
        });
        shot(h, "57-ghost");
    }

    fn closed(h: &mut Screen<'_>, id: &'static str) {
        h.click(id);
        std::thread::sleep(Duration::from_millis(350));
        h.advance(Duration::from_millis(500));
    }

    fn context() -> HeadlessAppContext {
        HeadlessAppContext::with_platform(
            gpui_kit::platform::current_platform(true).text_system(),
            Arc::new(ui_gpui::Assets),
            gpui_kit::platform::current_headless_renderer,
        )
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
                let save = |h: &mut Screen<'_>, screen: &str| {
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
                };
                tour(theme, size, &save);
                features(theme, size, &save);
                println!("rendered {prefix}");
            }
        }
    }
}
