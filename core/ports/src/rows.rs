//! Streaming rows out of a session in batches, so a result of any size needs a bounded amount of
//! memory.

use std::ops::ControlFlow;

use async_trait::async_trait;
use domain::{ResultColumn, Value};

/// A batch holds at most this many rows.
pub const BATCH_ROWS: usize = 1000;
/// ... and is handed over early once its values take about this many bytes.
pub const BATCH_BYTES: usize = 1024 * 1024;

/// Receives a streamed result. `Break` stops the statement; the sink keeps the reason.
#[async_trait]
pub trait RowSink: Send {
    /// Exactly once, before any rows, also for an empty result. No columns means the statement
    /// returns no result set; drivers that can tell beforehand do not run it when this breaks.
    async fn columns(&mut self, columns: Vec<ResultColumn>) -> ControlFlow<()>;

    /// The next rows, in order; never empty.
    async fn rows(&mut self, rows: Vec<Vec<Value>>) -> ControlFlow<()>;
}

/// How a stream ended, when it did not fail.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StreamOutcome {
    /// Rows handed to the sink.
    pub rows: u64,
    /// The row limit was reached and more rows existed.
    pub truncated: bool,
}

/// Collects rows into batches, for drivers that read one row at a time.
#[derive(Debug)]
pub struct Batcher {
    rows: Vec<Vec<Value>>,
    bytes: usize,
    limit: Option<u64>,
    taken: u64,
}

fn size_of_row(row: &[Value]) -> usize {
    row.iter()
        .map(|v| {
            std::mem::size_of::<Value>()
                + match v {
                    Value::Text(s) | Value::Decimal(s) | Value::Temporal(s) | Value::Json(s) => {
                        s.len()
                    }
                    Value::Bytes(b) => b.len(),
                    Value::Null | Value::Bool(_) | Value::Int(_) | Value::Float(_) => 0,
                }
        })
        .sum()
}

/// What to do after offering a row to a [`Batcher`].
#[derive(Debug, PartialEq)]
pub enum Push {
    /// Read the next row.
    More,
    /// Hand this batch to the sink, then read on.
    Full(Vec<Vec<Value>>),
    /// The row limit is reached and this row is one too many: stop reading, the result is
    /// truncated.
    Over,
}

impl Batcher {
    pub fn new(limit: Option<u32>) -> Self {
        Self {
            rows: Vec::new(),
            bytes: 0,
            limit: limit.map(u64::from),
            taken: 0,
        }
    }

    pub fn push(&mut self, row: Vec<Value>) -> Push {
        if self.limit.is_some_and(|l| self.taken >= l) {
            return Push::Over;
        }
        self.taken += 1;
        self.bytes += size_of_row(&row);
        self.rows.push(row);
        if self.rows.len() >= BATCH_ROWS || self.bytes >= BATCH_BYTES {
            self.bytes = 0;
            Push::Full(std::mem::take(&mut self.rows))
        } else {
            Push::More
        }
    }

    /// The rows not handed over yet (possibly none).
    pub fn rest(&mut self) -> Vec<Vec<Value>> {
        self.bytes = 0;
        std::mem::take(&mut self.rows)
    }

    /// Rows accepted so far.
    pub fn taken(&self) -> u64 {
        self.taken
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(n: i64) -> Vec<Value> {
        vec![Value::Int(n)]
    }

    #[test]
    fn batches_fill_by_row_count_and_keep_the_remainder() {
        let mut b = Batcher::new(None);
        let full: Vec<_> = (0..(BATCH_ROWS as i64 + 5))
            .filter_map(|n| match b.push(row(n)) {
                Push::Full(rows) => Some(rows.len()),
                _ => None,
            })
            .collect();
        assert_eq!(full, [BATCH_ROWS]);
        assert_eq!(b.rest().len(), 5);
        assert_eq!(b.taken(), BATCH_ROWS as u64 + 5);
    }

    #[test]
    fn large_rows_are_handed_over_early() {
        let mut b = Batcher::new(None);
        let big = vec![Value::Bytes(vec![0; BATCH_BYTES])];
        assert!(matches!(b.push(big), Push::Full(rows) if rows.len() == 1));
    }

    #[test]
    fn the_row_limit_only_truncates_when_a_further_row_exists() {
        let mut b = Batcher::new(Some(2));
        assert_eq!(b.push(row(1)), Push::More);
        assert_eq!(b.push(row(2)), Push::More);
        assert_eq!(b.push(row(3)), Push::Over);
        assert_eq!(b.rest().len(), 2);
    }
}
