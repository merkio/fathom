//! Words the front ends show, worked out in one place: where the selected tab is, what the
//! results grid holds and what a confirmation asks.

use application::usecases::{Rerun, RestorePhase};
use domain::{ConnectionProfile, Manifest};

use super::{ExportJob, JobKind, JobState, Presenter, ReviewKind, TabState};
use crate::bridge::TabId;
use crate::keymap::Action;

/// Said under the password field when the keychain keeps it.
pub const SECRETS_SAVED: &str = "Saved in the system keychain, never in the settings file.";

/// Said under the driver options of the connection form.
pub const OPTIONS_HELP: &str = "TLS: sslmode (disable, prefer, require, verify-ca, verify-full), \
                                sslrootcert, sslcert, sslkey. ClickHouse: secure=true. SQLite: \
                                mode=ro, create=true.";

/// The database to show next to an instance's name: a SQLite file by its file name, other
/// databases by their database name (empty when there is none).
pub fn database_label(c: &ConnectionProfile) -> String {
    let db = c.database.as_deref().unwrap_or("").trim();
    if c.driver_kind.as_str() == "sqlite" {
        std::path::Path::new(db)
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
    } else {
        db.to_owned()
    }
}

/// Where an instance lives, for subtitles and the status bar: `host:port`, or the file name for
/// a SQLite file.
pub fn place_label(c: &ConnectionProfile) -> String {
    if c.driver_kind.as_str() == "sqlite" {
        return database_label(c);
    }
    match c.port {
        Some(port) => format!("{}:{port}", c.host),
        None => c.host.clone(),
    }
}

/// A readable engine name for the status bar.
pub fn engine_name(kind: &str) -> String {
    match kind {
        "postgres" => "PostgreSQL".into(),
        "mysql" => "MySQL".into(),
        "sqlite" => "SQLite".into(),
        "clickhouse" => "ClickHouse".into(),
        other => other.to_owned(),
    }
}

/// 1-based line and column of the byte offset `cursor` in `text` (columns count characters).
pub fn cursor_position(text: &str, cursor: usize) -> (usize, usize) {
    let end = cursor.min(text.len());
    let end = (0..=end)
        .rev()
        .find(|i| text.is_char_boundary(*i))
        .unwrap_or(0);
    let before = &text[..end];
    let line = before.matches('\n').count() + 1;
    let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    (line, col)
}

fn plural(n: usize, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

/// The connection state shown at the left of the status bar, and the facts at its right.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusLine {
    pub connected: bool,
    /// Where the selected tab is: `host:port / database`, a file name, or nothing.
    pub place: String,
    pub engine: Option<String>,
    /// Line and column of the cursor, when a tab is selected.
    pub cursor: Option<(usize, usize)>,
}

/// The line under the results grid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultsFooter {
    pub showing: String,
    /// Said when the rows are not all of them.
    pub limited: Option<&'static str>,
    pub hint: String,
}

/// What the "Review changes" dialog says around the list of changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewSummary {
    /// "3 changes to public.users".
    pub title: String,
    /// The connection and database they are applied to.
    pub place: String,
    pub deletions: Option<String>,
    pub note: &'static str,
    pub apply: String,
}

/// The heading over the list of storage connections.
pub fn destinations_heading(count: usize) -> String {
    plural(count, "destination")
}

/// The heading over the list of saved connections in the instances dialog.
pub fn instances_heading(count: usize) -> String {
    plural(count, "instance")
}

impl Presenter {
    /// `connection / database / tab`, for the header.
    pub fn breadcrumb(&self) -> Option<String> {
        let t = self.selected_tab()?;
        let connection = self
            .open
            .iter()
            .find(|o| o.connection == t.connection)
            .map_or("", |o| o.name.as_str());
        Some(match &t.database {
            Some(db) => format!("{connection} / {db} / {}", t.title),
            None => format!("{connection} / {}", t.title),
        })
    }

    pub fn status_line(&self) -> StatusLine {
        let tab = self.selected_tab();
        let open = tab.and_then(|t| self.open.iter().find(|o| o.connection == t.connection));
        let profile = open.and_then(|o| self.connections.iter().find(|c| c.id == o.connection));
        let place = match (open, profile) {
            (Some(o), Some(c)) => {
                let place = place_label(c);
                // The tab's real database; a SQLite file is already the place.
                let db = tab.and_then(|t| t.database.clone()).unwrap_or_default();
                let text = if db.is_empty() {
                    place
                } else {
                    format!("{place} / {db}")
                };
                if text.is_empty() {
                    o.name.clone()
                } else {
                    text
                }
            }
            _ => String::new(),
        };
        StatusLine {
            connected: open.is_some() && profile.is_some(),
            place,
            engine: profile.map(|c| engine_name(c.driver_kind.as_str())),
            cursor: tab.map(|t| cursor_position(&t.text, self.cursor_of(t.id))),
        }
    }

    pub fn results_footer(&mut self, tab: TabId) -> Option<ResultsFooter> {
        let (total, truncated) =
            self.tabs
                .iter()
                .find(|t| t.id == tab)
                .and_then(|t| match &t.state {
                    TabState::Done(r) if !r.columns.is_empty() => Some((r.rows.len(), r.truncated)),
                    _ => None,
                })?;
        let shown = self.visible_rows(tab).len();
        let range = if shown == 0 {
            "0".to_owned()
        } else {
            format!("1\u{2013}{shown}")
        };
        let limited = truncated.then(|| {
            if self.features.export && self.export_can_rerun() {
                "limited: more rows exist, Export saves more"
            } else {
                // A statement that writes is not run again.
                "limited: more rows exist, but are not shown"
            }
        });
        let hint = if self.grid_source(tab).is_some() {
            format!(
                "Double-click to edit \u{00B7} Ctrl+C copy \u{00B7} {} stage deletion",
                self.keymap.hint(Action::StageDeletion).unwrap_or_default()
            )
        } else {
            "Ctrl+C copy".to_owned()
        };
        Some(ResultsFooter {
            showing: format!("Showing {range} of {total} rows"),
            limited,
            hint,
        })
    }

    /// "2 pending changes" and what they are, while row edits are staged.
    pub fn pending_summary(&self, tab: TabId) -> Option<(String, String)> {
        let (edits, deletions) = self.pending_counts(tab);
        (edits + deletions > 0).then(|| {
            (
                plural(edits + deletions, "pending change"),
                format!(
                    "{} \u{00B7} {} \u{00B7} not applied to database",
                    plural(edits, "edit"),
                    plural(deletions, "deletion")
                ),
            )
        })
    }

    pub fn review_summary(&mut self, tab: TabId) -> ReviewSummary {
        let lines = self.review_lines(tab);
        let deletions = lines
            .iter()
            .filter(|l| l.kind == ReviewKind::Delete)
            .count();
        let table = self
            .grid_source(tab)
            .map(|s| format!("{}.{}", s.schema, s.table))
            .unwrap_or_default();
        let place = self
            .tabs
            .iter()
            .find(|t| t.id == tab)
            .and_then(|t| {
                let open = self.open.iter().find(|o| o.connection == t.connection)?;
                Some(match &t.database {
                    Some(db) => format!("{} / {db}", open.name),
                    None => open.name.clone(),
                })
            })
            .unwrap_or_default();
        let note = if self.applies_atomically(tab) {
            "All changes run in one transaction. If any change fails, none are applied. Inside a \
             transaction you opened yourself they become part of it and stay uncommitted."
        } else {
            "This database has no transactions: changes are applied one by one, and a failure \
             leaves the earlier ones applied."
        };
        ReviewSummary {
            title: format!("{} to {table}", plural(lines.len(), "change")),
            place,
            deletions: (deletions > 0)
                .then(|| format!("{} will be permanently deleted.", plural(deletions, "row"))),
            note,
            apply: format!("Apply {}", plural(lines.len(), "change")),
        }
    }

    /// The question before a database switch drops staged edits.
    pub fn switch_question(&self) -> Option<String> {
        self.confirm_switch.as_ref().map(|(_, database)| {
            format!(
                "This tab has row edits that are not applied. Switching to `{database}` drops \
                 them."
            )
        })
    }

    /// The question before a saved connection is deleted.
    pub fn delete_connection_question(&self) -> Option<String> {
        let id = self.deleting_connection?;
        let name = self
            .connections
            .iter()
            .find(|c| c.id == id)
            .map_or("", |c| c.name.as_str());
        Some(format!(
            "Delete `{name}` and its saved password? The databases on the server are not \
             touched."
        ))
    }

    /// The question before a storage connection is deleted.
    pub fn delete_storage_question(&self) -> Option<String> {
        let name = self.deleting_storage.as_ref()?;
        Some(format!(
            "Delete the storage connection `{name}` and its saved keys? The files stored there \
             are not touched."
        ))
    }

    /// "Export results", "Export table" or "Export 3 tables".
    pub fn export_title(&self) -> String {
        match self.export.tables.len() {
            0 => "Export results".to_owned(),
            1 => "Export table".to_owned(),
            n => format!("Export {n} tables"),
        }
    }

    /// The export dialog's main button.
    pub fn export_button(&self) -> String {
        match self.export.tables.len() {
            0 if self.export.selected_only => {
                format!("Export {} rows", self.selected_row_count())
            }
            0 => "Export".to_owned(),
            _ => self.export_title(),
        }
    }

    /// The statement would be run again and the user has not agreed to that yet.
    pub fn export_unconfirmed(&self) -> bool {
        self.export.tables.is_empty()
            && matches!(self.export.rerun, Rerun::NeedsConfirmation(_))
            && !self.export.selected_only
            && !self.export.on_screen
            && !self.export.confirm_rerun
    }

    /// "Copy", saying so in the status bar.
    pub fn copy_ticked(&mut self, tab: TabId) -> Option<String> {
        let text = self.copy_selected_text(tab)?;
        self.status_info("Copied the ticked rows");
        Some(text)
    }

    /// "Copy row", ticked or not, saying so in the status bar.
    pub fn copy_row(&mut self, tab: TabId, row: usize) -> Option<String> {
        let text = self.rows_text(tab, &[row].into())?;
        self.status_info("Copied the row");
        Some(text)
    }

    /// "Copy cell", saying so in the status bar.
    pub fn copy_cell(&mut self, tab: TabId, row: usize, col: usize) -> Option<String> {
        let text = self.cell_copy_text(tab, row, col)?;
        self.status_info("Copied the cell");
        Some(text)
    }
}

/// A readable name for a storage adapter kind.
pub fn kind_label(kind: &str) -> String {
    match kind {
        "local" => "Local folder".into(),
        "s3" => "Amazon S3".into(),
        "smb" => "SMB".into(),
        "nfs" => "NFS".into(),
        other => other.to_uppercase(),
    }
}

/// "1.2 MB".
pub fn size_label(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 999.95 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

/// How long ago something happened.
pub fn age_label(seconds: u64) -> String {
    match seconds {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", seconds / 60),
        3600..86_400 => format!("{} h ago", seconds / 3600),
        _ => format!("{} days ago", seconds / 86_400),
    }
}

/// A backup in one line, for the list to restore from.
pub fn manifest_label(m: &Manifest) -> String {
    format!(
        "{}   {}   {} {}   {}   {}",
        m.created_at,
        m.database,
        m.engine,
        m.server_version,
        m.content.label(),
        size_label(m.size)
    )
}

/// How a job's state reads: as news, as success or as a failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Muted,
    Success,
    Danger,
}

/// Said where a backup is made.
pub const BACKUP_NOT_ENCRYPTED: &str =
    "Fathom does not encrypt backups: protect the storage (S3 can encrypt on the server).";
/// Said where each database's backup will be found.
pub const BACKUP_LAYOUT: &str =
    "Each database goes to <folder>/<connection>/<database>/<UTC time>/.";
/// Said before a restore is reviewed.
pub const RESTORE_WARNING: &str =
    "Restoring runs the SQL stored in the backup. Only restore backups you trust.";

/// Said under a running export that uses the tab's session.
pub const HOLDS_SESSION: &str =
    "Runs in the tab's session: other queries of that session wait until it is done.";

impl ExportJob {
    pub fn title(&self) -> String {
        match self.kind {
            JobKind::Export => self.file.clone(),
            JobKind::Backup => format!("Backup of {}", self.file),
            JobKind::Restore => format!("Restore into {}", self.file),
        }
    }

    /// Where the job stands.
    pub fn status(&self) -> (String, Tone) {
        let progress = match self.kind {
            JobKind::Export => format!("{} rows, {}", self.rows, size_label(self.bytes)),
            JobKind::Backup => format!("{} written", size_label(self.bytes)),
            JobKind::Restore => {
                let doing = match self.phase {
                    Some(RestorePhase::Restoring) => "Restoring",
                    _ => "Checking the file",
                };
                let total = self
                    .total
                    .map_or_else(String::new, |t| format!(" of {}", size_label(t)));
                format!("{doing}: {}{total}", size_label(self.bytes))
            }
        };
        match &self.state {
            JobState::Queued => ("Waiting for a free slot".to_owned(), Tone::Muted),
            JobState::Running => (progress, Tone::Muted),
            JobState::Cancelling => ("Cancelling...".to_owned(), Tone::Muted),
            JobState::Done(done) => {
                let text = match self.kind {
                    JobKind::Export => {
                        let more = if done.truncated {
                            " (row limit reached)"
                        } else {
                            ""
                        };
                        format!("Done: {progress}{more} - {}", done.location)
                    }
                    JobKind::Backup => {
                        format!("Backed up: {} - {}", size_label(done.bytes), done.location)
                    }
                    JobKind::Restore => format!("Restored into {}", done.location),
                };
                (text, Tone::Success)
            }
            JobState::Cancelled => match self.kind {
                JobKind::Restore => ("Cancelled".to_owned(), Tone::Muted),
                _ => ("Cancelled; no file was written".to_owned(), Tone::Muted),
            },
            JobState::Failed(message) => (message.clone(), Tone::Danger),
        }
    }
}

#[cfg(test)]
mod tests {
    use domain::{ConnectionProfile, DriverKind};

    use super::*;

    #[test]
    fn places_and_databases_are_labelled_readably() {
        let mut pg = ConnectionProfile::new("x", DriverKind::new("postgres"), "db.local");
        pg.port = Some(5432);
        pg.database = Some("commerce".into());
        assert_eq!(place_label(&pg), "db.local:5432");
        assert_eq!(database_label(&pg), "commerce");
        pg.port = None;
        assert_eq!(place_label(&pg), "db.local");
        let mut lite = ConnectionProfile::new("y", DriverKind::new("sqlite"), "local");
        lite.database = Some("/data/shop/app.db".into());
        assert_eq!(place_label(&lite), "app.db", "a file is shown by its name");
        assert_eq!(database_label(&lite), "app.db");
        lite.database = None;
        assert_eq!(place_label(&lite), "");
    }

    #[test]
    fn engine_names_are_readable_and_unknown_kinds_pass_through() {
        assert_eq!(engine_name("postgres"), "PostgreSQL");
        assert_eq!(engine_name("clickhouse"), "ClickHouse");
        assert_eq!(engine_name("duckdb"), "duckdb");
    }

    #[test]
    fn cursor_position_is_one_based() {
        assert_eq!(cursor_position("", 0), (1, 1));
        assert_eq!(cursor_position("select 1", 6), (1, 7));
        assert_eq!(cursor_position("a\nbc", 3), (2, 2));
    }

    #[test]
    fn cursor_position_counts_characters_not_bytes() {
        // "é" is two bytes; the cursor after it is column 2.
        assert_eq!(cursor_position("éx", 2), (1, 2));
    }

    #[test]
    fn cursor_position_tolerates_out_of_range_and_mid_character_offsets() {
        assert_eq!(cursor_position("ab", 99), (1, 3));
        assert_eq!(cursor_position("é", 1), (1, 1));
    }
}
