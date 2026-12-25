//! Looking at and copying one result cell: long text in full, binary values as a hex dump.

use domain::Value;

use super::{Presenter, TabState};
use crate::bridge::TabId;

/// How much of a binary value the hex dump shows.
const DUMPED_BYTES: usize = 4096;

/// One cell shown in full. It holds its own text, so a new result does not change it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellView {
    pub column: String,
    pub data_type: String,
    /// "12 characters", "6 bytes" or "no value".
    pub size: String,
    /// The whole value (binary: a hex dump; NULL: empty).
    pub text: String,
    pub null: bool,
    pub binary: bool,
}

/// Offsets, hex and printable characters, 16 bytes a line.
pub fn hex_dump(bytes: &[u8]) -> String {
    let mut lines: Vec<String> = bytes
        .chunks(16)
        .take(DUMPED_BYTES / 16)
        .enumerate()
        .map(|(n, row)| {
            let hex: Vec<String> = row.iter().map(|b| format!("{b:02x}")).collect();
            let text: String = row
                .iter()
                .map(|b| {
                    if (0x20..0x7f).contains(b) {
                        char::from(*b)
                    } else {
                        '.'
                    }
                })
                .collect();
            format!("{:08x}  {:<47}  {text}", n * 16, hex.join(" "))
        })
        .collect();
    if bytes.len() > DUMPED_BYTES {
        lines.push(format!("... {} more bytes", bytes.len() - DUMPED_BYTES));
    }
    lines.join("\n")
}

impl Presenter {
    fn cell(&self, tab: TabId, row: usize, col: usize) -> Option<(&domain::ResultColumn, &Value)> {
        match &self.tabs.iter().find(|t| t.id == tab)?.state {
            TabState::Done(result) => {
                Some((result.columns.get(col)?, result.rows.get(row)?.get(col)?))
            }
            _ => None,
        }
    }

    /// "View value": shows the whole cell.
    pub fn view_cell(&mut self, tab: TabId, row: usize, col: usize) {
        let Some((column, value)) = self.cell(tab, row, col) else {
            return;
        };
        let (text, size) = match value {
            Value::Null => (String::new(), "no value".to_owned()),
            Value::Bytes(b) => (hex_dump(b), format!("{} bytes", b.len())),
            other => {
                let text = other.display();
                let size = format!("{} characters", text.chars().count());
                (text, size)
            }
        };
        self.viewer = Some(CellView {
            column: column.name.clone(),
            data_type: column.data_type.0.clone(),
            size,
            text,
            null: value.is_null(),
            binary: matches!(value, Value::Bytes(_)),
        });
    }

    pub fn close_viewer(&mut self) {
        self.viewer = None;
    }

    /// What "Copy cell" puts on the clipboard: what the cell shows, and nothing for NULL.
    pub fn cell_copy_text(&self, tab: TabId, row: usize, col: usize) -> Option<String> {
        let (_, value) = self.cell(tab, row, col)?;
        Some(if value.is_null() {
            String::new()
        } else {
            value.display()
        })
    }

    /// A double-click (or Enter) on a cell: keeps a row marked for deletion, edits where that
    /// is possible, and shows the whole value otherwise. Binary values are shown: "Edit cell"
    /// still replaces them, for setting NULL.
    pub fn open_cell(&mut self, tab: TabId, row: usize, col: usize) {
        let deleted = self
            .tabs
            .iter()
            .find(|t| t.id == tab)
            .is_some_and(|t| t.grid.deleted.contains(&row));
        if deleted {
            self.unstage_delete(tab, row);
            return;
        }
        let binary = matches!(self.cell(tab, row, col), Some((_, Value::Bytes(_))));
        if !binary && self.cell_is_editable(tab, row, col) {
            self.begin_cell_edit(tab, row, col);
        } else {
            self.view_cell(tab, row, col);
        }
    }
}
