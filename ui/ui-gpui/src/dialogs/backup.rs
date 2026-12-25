//! Backing up, restoring a backup (with the review before it and deleting) and the history.
//! What is offered and refused is decided by the presenter and the use cases.

use application::usecases::{RestoreCheck, RestoreMode};
use client_core::presenter::{
    BACKUP_LAYOUT, BACKUP_NOT_ENCRYPTED, Load, Presenter, RESTORE_WARNING, age_label,
    manifest_label, size_label,
};
use domain::{BackupContent, DatabaseModel};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Disableable as _, Selectable as _, Sizable as _, StyledExt as _};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, IntoElement, Render, SharedString, Subscription, Window, div,
    px, uniform_list,
};

use super::{Built, footer, scrolling, subtitle};
use crate::forms::{Bound, BoundSpec, choices, labelled, picker, storage_picker, tell, telling};
use crate::model::{Changed, Model};
use crate::theme::{self, palette};
use crate::widgets::{busy, muted, note, said};

const ROW: f32 = 24.;

/// A list of ticks that may be long: only the rows in view are drawn.
fn ticks(
    id: &'static str,
    items: Vec<(SharedString, bool)>,
    rows: usize,
    model: &Entity<Model>,
    toggle: impl Fn(&mut Presenter, usize) + 'static,
) -> AnyElement {
    let count = items.len();
    let model = model.clone();
    let toggle = std::rc::Rc::new(toggle);
    uniform_list(id, count, move |range, _, _| {
        range
            .map(|ix| {
                let (label, on) = items[ix].clone();
                let (model, toggle) = (model.clone(), toggle.clone());
                div().h(px(ROW)).flex().items_center().child(
                    Checkbox::new((id, ix))
                        .small()
                        .checked(on)
                        .label(label.clone())
                        .accessibility_label(label)
                        .on_change(move |_, _, cx| tell(&model, cx, |p| toggle(p, ix))),
                )
            })
            .collect()
    })
    .h(px(count.clamp(1, rows) as f32 * ROW))
    .into_any_element()
}

struct Backup {
    model: Entity<Model>,
    folder: Bound,
    _subscription: Subscription,
}

impl Render for Backup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let presenter = self.model.read(cx).presenter();
        let Some(dialog) = presenter.backup_dialog.as_ref() else {
            return div();
        };
        let server = presenter
            .connections
            .iter()
            .find(|c| c.id == dialog.connection)
            .map_or_else(String::new, |c| c.name.clone());
        let databases: Vec<(SharedString, bool)> = dialog
            .databases
            .iter()
            .map(|(name, picked)| (name.clone().into(), *picked))
            .collect();
        let names: Vec<String> = dialog.databases.iter().map(|d| d.0.clone()).collect();
        let picked = dialog.picked().len();
        let error = dialog.error.clone();
        let destination = dialog.destination.clone();
        let folder = dialog.folder.clone();
        let mut options_views: Vec<AnyElement> = Vec::new();
        match &dialog.options {
            Load::Loading => {
                options_views.push(busy("Asking the server...", cx).into_any_element())
            }
            Load::Failed(e) => options_views.push(
                said("backup-options-error", e.clone())
                    .text_color(p.danger)
                    .into_any_element(),
            ),
            Load::Ready(options) => {
                let capabilities = &options.capabilities;
                if capabilities.contents.len() > 1 {
                    let contents = BackupContent::ALL
                        .into_iter()
                        .filter(|c| capabilities.contents.contains(c))
                        .map(|c| (c, SharedString::from(c.label()), true));
                    options_views.push(
                        labelled(
                            "Contents",
                            choices(
                                "backup-content",
                                contents,
                                &dialog.content,
                                &self.model,
                                |p, content| {
                                    if let Some(d) = p.backup_dialog.as_mut() {
                                        d.content = content;
                                    }
                                },
                            ),
                            cx,
                        )
                        .into_any_element(),
                    );
                }
                if capabilities.formats.len() > 1 {
                    let formats = capabilities
                        .formats
                        .iter()
                        .map(|f| (f.id.clone(), SharedString::from(f.label.clone()), true));
                    options_views.push(
                        labelled(
                            "Format",
                            choices(
                                "backup-format",
                                formats,
                                &dialog.format,
                                &self.model,
                                |p, format| {
                                    if let Some(d) = p.backup_dialog.as_mut() {
                                        d.format = format;
                                    }
                                },
                            ),
                            cx,
                        )
                        .into_any_element(),
                    );
                }
                if dialog.can_choose_tables() {
                    let model = self.model.clone();
                    options_views.push(
                        Checkbox::new("choose-tables")
                            .small()
                            .checked(dialog.choose_tables)
                            .label("Only chosen tables")
                            .accessibility_label("Only chosen tables")
                            .on_change(move |on: &bool, _, cx| {
                                let on = *on;
                                tell(&model, cx, |p| {
                                    if let Some(d) = p.backup_dialog.as_mut() {
                                        d.choose_tables = on;
                                    }
                                });
                            })
                            .into_any_element(),
                    );
                    if dialog.choose_tables {
                        let tables = options
                            .tables
                            .iter()
                            .map(|t| {
                                let label = format!("{}.{}", t.schema, t.name);
                                (label.into(), dialog.tables.contains(t))
                            })
                            .collect();
                        let all = options.tables.clone();
                        options_views.push(
                            ticks("backup-table", tables, 5, &self.model, move |p, ix| {
                                if let Some(table) = all.get(ix) {
                                    p.toggle_backup_table(table);
                                }
                            })
                            .into_any_element(),
                        );
                    }
                }
                options_views.extend(
                    capabilities
                        .notes
                        .iter()
                        .map(|n| note(n.clone(), cx).into_any_element()),
                );
            }
        }
        self.folder.sync(&folder, window, cx);
        let start = if picked > 1 {
            format!("Back up {picked} databases")
        } else {
            "Back up".to_owned()
        };
        let body = scrolling("backup-body", window)
            .child(subtitle(format!("From {server}"), cx))
            .child(labelled(
                "Databases",
                ticks(
                    "backup-database",
                    databases,
                    5,
                    &self.model,
                    move |p, ix| {
                        if let Some(name) = names.get(ix) {
                            p.toggle_backup_database(name);
                        }
                    },
                ),
                cx,
            ))
            .children(options_views)
            .child(labelled(
                "To",
                div()
                    .flex()
                    .gap_2()
                    .child(storage_picker(
                        "backup-storage",
                        destination.as_deref(),
                        &self.model,
                        cx,
                        |p, name| {
                            if let Some(d) = p.backup_dialog.as_mut() {
                                d.destination = Some(name.to_owned());
                            }
                        },
                    ))
                    .child(
                        Button::new("backup-manage-storage")
                            .link()
                            .small()
                            .label("Manage connections...")
                            .on_click(telling(&self.model, Presenter::open_storage_dialog)),
                    ),
                cx,
            ))
            .child(labelled(
                "Folder path",
                self.folder.input("Folder path"),
                cx,
            ))
            .child(note(BACKUP_LAYOUT, cx))
            .child(
                said("backup-encryption", BACKUP_NOT_ENCRYPTED)
                    .text_size(px(theme::SMALL))
                    .text_color(p.warning),
            );
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(body)
            .children(error.map(|e| said("backup-error", e).text_color(p.danger)))
            .child(
                footer()
                    .child(
                        Button::new("cancel-backup")
                            .outline()
                            .small()
                            .label("Cancel")
                            .on_click(telling(&self.model, Presenter::close_backup_dialog)),
                    )
                    .child(
                        Button::new("start-backup")
                            .primary()
                            .small()
                            .label(start.clone())
                            .accessibility_label(start)
                            .disabled(picked == 0)
                            .on_click(telling(&self.model, Presenter::start_backup)),
                    ),
            )
    }
}

pub(super) fn backup(model: Entity<Model>, window: &mut Window, cx: &mut App) -> Built {
    let folder = model
        .read(cx)
        .presenter()
        .backup_dialog
        .as_ref()
        .map_or_else(String::new, |d| d.folder.clone());
    let view = cx.new(|cx| {
        let folder = Bound::new(
            &model,
            BoundSpec::new(folder)
                .placeholder("Optional, e.g. backups/")
                .enter(Presenter::start_backup),
            |p, text| {
                if let Some(d) = p.backup_dialog.as_mut() {
                    d.folder = text;
                }
            },
            window,
            cx,
        );
        let subscription = cx.subscribe(&model, |_, _, _: &Changed, cx| cx.notify());
        Backup {
            model,
            folder,
            _subscription: subscription,
        }
    });
    Built {
        view: view.into(),
        width: px(580.),
        title: "Back up databases".into(),
        confirm: None,
    }
}

struct Restore {
    model: Entity<Model>,
    database: Bound,
    confirmation: Bound,
    _subscription: Subscription,
}

impl Restore {
    /// What the review found, and what it asks for.
    fn review(&self, check: &RestoreCheck, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = palette(cx);
        let mut out: Vec<AnyElement> = check
            .warnings
            .iter()
            .enumerate()
            .map(|(ix, w)| {
                said(("restore-warning", ix), w.clone())
                    .text_size(px(theme::SMALL))
                    .text_color(p.warning)
                    .into_any_element()
            })
            .collect();
        if let Some(refusal) = &check.refusal {
            out.push(
                said("restore-refusal", refusal.clone())
                    .text_color(p.danger)
                    .into_any_element(),
            );
            return out;
        }
        out.push(
            said(
                "restore-checked",
                "The restore was checked and nothing has changed yet.",
            )
            .into_any_element(),
        );
        if check.can_restore_owners {
            let owners = self
                .model
                .read(cx)
                .presenter()
                .restore_dialog
                .as_ref()
                .is_some_and(|d| d.owners);
            let model = self.model.clone();
            out.push(
                Checkbox::new("restore-owners")
                    .small()
                    .checked(owners)
                    .label("Also restore owners and privileges")
                    .accessibility_label("Also restore owners and privileges")
                    .on_change(move |on: &bool, _, cx| {
                        let on = *on;
                        tell(&model, cx, |p| {
                            if let Some(d) = p.restore_dialog.as_mut() {
                                d.owners = on;
                            }
                        });
                    })
                    .into_any_element(),
            );
        }
        if let Some(name) = &check.confirm {
            let label = format!("Type `{name}` to go on:");
            out.push(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().font_bold().child(label.clone()))
                    .child(self.confirmation.input(label))
                    .into_any_element(),
            );
        }
        out
    }
}

impl Render for Restore {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let Some(dialog) = self.model.read(cx).presenter().restore_dialog.as_ref() else {
            return div();
        };
        let (database, confirmation) = (dialog.database.clone(), dialog.confirmation.clone());
        self.database.sync(&database, window, cx);
        self.confirmation.sync(&confirmation, window, cx);
        let presenter = self.model.read(cx).presenter();
        let Some(dialog) = presenter.restore_dialog.as_ref() else {
            return div();
        };
        let destination = dialog.destination.clone();
        let selected = dialog.selected.clone();
        let mode = dialog.mode;
        let (job, confirm_delete, ready) = (dialog.job, dialog.confirm_delete, dialog.ready());
        let file = dialog
            .connection
            .is_some_and(|c| presenter.model_of(c) == DatabaseModel::Single);
        let connections: Vec<(domain::ConnectionId, String)> = presenter
            .connections
            .iter()
            .map(|c| (c.id, c.name.clone()))
            .collect();
        let chosen = dialog.connection;
        let connection_name = connections
            .iter()
            .find(|c| Some(c.0) == chosen)
            .map_or_else(|| "Choose a connection...".to_owned(), |c| c.1.clone());
        let mut list: Vec<AnyElement> = Vec::new();
        match &dialog.list {
            Load::Loading => list.push(busy("Reading the manifests...", cx).into_any_element()),
            Load::Failed(e) => list.push(
                said("backups-error", e.clone())
                    .text_color(p.danger)
                    .into_any_element(),
            ),
            Load::Ready(backups) => {
                if backups.entries.is_empty() {
                    list.push(muted("There are no backups here yet.", cx).into_any_element());
                }
                if backups.truncated {
                    list.push(note("Not every file was looked at.", cx).into_any_element());
                }
                let rows: Vec<_> = backups
                    .entries
                    .iter()
                    .enumerate()
                    .map(|(ix, entry)| {
                        let on = selected.as_ref() == Some(&entry.path);
                        let label = match &entry.manifest {
                            Ok(m) => manifest_label(m),
                            Err(e) => format!("{}: {e}", entry.path),
                        };
                        let path = entry.path.clone();
                        Button::new(("backup-entry", ix))
                            .ghost()
                            .small()
                            .w_full()
                            .justify_start()
                            .selected(on)
                            .aria_selected(on)
                            .accessibility_label(label.clone())
                            .tooltip(entry.path.clone())
                            .child(div().w_full().truncate().child(label))
                            .on_click(telling(&self.model, move |p| p.select_backup(&path)))
                    })
                    .collect();
                if !rows.is_empty() {
                    list.push(
                        div()
                            .id("backup-list")
                            .flex_shrink_0()
                            .max_h(px(140.))
                            .overflow_y_scroll()
                            .children(rows)
                            .into_any_element(),
                    );
                }
            }
        }
        let mut review = None;
        let (check, reviewed): (Vec<AnyElement>, bool) = match &dialog.check {
            None => (
                vec![
                    said("restore-trust", RESTORE_WARNING)
                        .text_size(px(theme::SMALL))
                        .text_color(p.warning)
                        .into_any_element(),
                ],
                false,
            ),
            Some(Load::Loading) => (
                vec![busy("Looking at the server...", cx).into_any_element()],
                false,
            ),
            Some(Load::Failed(e)) => (
                vec![
                    said("restore-error", e.clone())
                        .text_color(p.danger)
                        .into_any_element(),
                ],
                false,
            ),
            Some(Load::Ready(check)) => {
                review = Some(check.clone());
                (Vec::new(), true)
            }
        };
        let ids: Vec<domain::ConnectionId> = connections.iter().map(|c| c.0).collect();
        let options = connections
            .iter()
            .map(|(id, name)| (name.clone().into(), Some(*id) == chosen))
            .collect();
        let modes = [
            (RestoreMode::NewDatabase, "A new database"),
            (RestoreMode::Existing, "An existing database"),
        ]
        .map(|(m, label)| (m, SharedString::from(label), true));
        let database_label = if file {
            "Full path of the database file"
        } else {
            "Database name"
        };
        let check = match review {
            Some(review) => self.review(&review, cx),
            None => check,
        };
        let body = scrolling("restore-body", window)
            .child(subtitle(
                "Backups are found by their manifests in the storage.",
                cx,
            ))
            .child(labelled(
                "Storage",
                div()
                    .flex()
                    .gap_2()
                    .child(storage_picker(
                        "restore-storage",
                        destination.as_deref(),
                        &self.model,
                        cx,
                        |p, name| p.choose_backup_storage(name),
                    ))
                    .child(
                        Button::new("refresh-backups")
                            .outline()
                            .small()
                            .label("Refresh")
                            .on_click(telling(&self.model, Presenter::refresh_backups)),
                    )
                    .child(
                        Button::new("restore-manage-storage")
                            .link()
                            .small()
                            .label("Manage connections...")
                            .on_click(telling(&self.model, Presenter::open_storage_dialog)),
                    ),
                cx,
            ))
            .children(list)
            .child(labelled(
                "Restore into",
                div()
                    .flex()
                    .gap_2()
                    .child(picker(
                        "restore-connection",
                        "Connection",
                        connection_name,
                        options,
                        &self.model,
                        move |p, ix| {
                            if let Some(id) = ids.get(ix).copied() {
                                p.edit_restore(|d| d.connection = Some(id));
                            }
                        },
                    ))
                    .child(choices(
                        "restore-mode",
                        modes,
                        &mode,
                        &self.model,
                        |p, mode| p.edit_restore(|d| d.mode = mode),
                    )),
                cx,
            ))
            .child(labelled(
                database_label,
                self.database.input(database_label),
                cx,
            ))
            .children(check);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(body)
            .when(job.is_some(), |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(Spinner::new().small())
                        .child(muted(
                            "Restoring; progress and Cancel are in the jobs list.",
                            cx,
                        )),
                )
            })
            .when(confirm_delete, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            said(
                                "delete-backup-question",
                                "Delete this backup? Its manifest and data file are removed.",
                            )
                            .flex_1()
                            .text_color(p.danger),
                        )
                        .child(
                            Button::new("confirm-delete-backup")
                                .danger()
                                .small()
                                .label("Delete backup")
                                .on_click(telling(&self.model, Presenter::confirm_delete_backup)),
                        )
                        .child(
                            Button::new("keep-backup")
                                .outline()
                                .small()
                                .label("Keep it")
                                .on_click(telling(&self.model, Presenter::cancel_delete_backup)),
                        ),
                )
            })
            .child(
                footer()
                    .justify_between()
                    .child(
                        Button::new("delete-backup")
                            .outline()
                            .small()
                            .label("Delete...")
                            .disabled(selected.is_none() || confirm_delete)
                            .on_click(telling(&self.model, Presenter::request_delete_backup)),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                Button::new("close-restore")
                                    .outline()
                                    .small()
                                    .label("Close")
                                    .on_click(telling(
                                        &self.model,
                                        Presenter::close_restore_dialog,
                                    )),
                            )
                            .when(reviewed, |d| {
                                d.child(
                                    Button::new("start-restore")
                                        .primary()
                                        .small()
                                        .label("Restore")
                                        .disabled(!ready)
                                        .on_click(telling(&self.model, Presenter::start_restore)),
                                )
                            })
                            .when(!reviewed, |d| {
                                d.child(
                                    Button::new("review-restore")
                                        .primary()
                                        .small()
                                        .label("Review restore")
                                        .disabled(selected.is_none() || job.is_some())
                                        .on_click(telling(&self.model, Presenter::review_restore)),
                                )
                            }),
                    ),
            )
    }
}

pub(super) fn restore(model: Entity<Model>, window: &mut Window, cx: &mut App) -> Built {
    let database = model
        .read(cx)
        .presenter()
        .restore_dialog
        .as_ref()
        .map_or_else(String::new, |d| d.database.clone());
    let view = cx.new(|cx| {
        let database = Bound::new(
            &model,
            BoundSpec::new(database),
            |p, text| {
                if p.restore_dialog
                    .as_ref()
                    .is_some_and(|d| d.database != text)
                {
                    p.edit_restore(|d| d.database = text);
                }
            },
            window,
            cx,
        );
        let confirmation = Bound::new(
            &model,
            BoundSpec::new(""),
            |p, text| {
                if let Some(d) = p.restore_dialog.as_mut() {
                    d.confirmation = text;
                }
            },
            window,
            cx,
        );
        let subscription = cx.subscribe(&model, |_, _, _: &Changed, cx| cx.notify());
        Restore {
            model,
            database,
            confirmation,
            _subscription: subscription,
        }
    });
    Built {
        view: view.into(),
        width: px(720.),
        title: "Restore a backup".into(),
        confirm: None,
    }
}

struct History {
    model: Entity<Model>,
    _subscription: Subscription,
}

impl Render for History {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let presenter = self.model.read(cx).presenter();
        let Some(history) = presenter.backup_history.as_ref() else {
            return div();
        };
        let body: AnyElement = match history {
            Load::Loading => busy("Reading...", cx).into_any_element(),
            Load::Failed(e) => said("history-error", e.clone())
                .text_color(p.danger)
                .into_any_element(),
            Load::Ready(records) if records.is_empty() => {
                muted("No backups yet.", cx).into_any_element()
            }
            Load::Ready(records) => div()
                .id("backup-history-list")
                .flex_shrink_0()
                .max_h(px(340.))
                .overflow_y_scroll()
                .children(records.iter().enumerate().map(|(ix, r)| {
                    let connection = presenter
                        .connections
                        .iter()
                        .find(|c| c.id == r.connection_id)
                        .map_or("(deleted connection)", |c| c.name.as_str());
                    let ago = r
                        .started_at
                        .elapsed()
                        .map_or_else(|_| String::new(), |d| age_label(d.as_secs()));
                    let (detail, color) = match &r.error {
                        None => (
                            format!(
                                "{}, {} to {}: {}",
                                r.content.label(),
                                size_label(r.size),
                                r.destination,
                                r.path
                            ),
                            p.text_muted,
                        ),
                        Some(e) => (format!("Failed: {e}"), p.danger),
                    };
                    div()
                        .py_1()
                        .border_b_1()
                        .border_color(p.border)
                        .child(
                            said(
                                ("history-entry", ix),
                                format!("{connection} / {}   {ago}", r.database),
                            )
                            .font_bold(),
                        )
                        .child(
                            said(("history-detail", ix), detail)
                                .text_size(px(theme::SMALL))
                                .text_color(color),
                        )
                }))
                .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(subtitle(
                "Made from this computer. Backups themselves are listed under Restore.",
                cx,
            ))
            .child(body)
            .child(
                footer().child(
                    Button::new("close-history")
                        .outline()
                        .small()
                        .label("Close")
                        .on_click(telling(&self.model, Presenter::close_backup_history)),
                ),
            )
    }
}

pub(super) fn history(model: Entity<Model>, cx: &mut App) -> Built {
    let view = cx.new(|cx| {
        let subscription = cx.subscribe(&model, |_, _, _: &Changed, cx| cx.notify());
        History {
            model,
            _subscription: subscription,
        }
    });
    Built {
        view: view.into(),
        width: px(680.),
        title: "Backup history".into(),
        confirm: None,
    }
}
