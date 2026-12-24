//! Helpers for the memory-budget tests. The measuring itself needs a `#[global_allocator]`, so
//! each such test is a binary of its own.

use std::ops::ControlFlow;

use async_trait::async_trait;
use domain::{QueryRequest, ResultColumn, Value};
use ports::{DbSession, RowSink};

/// Counts what a stream delivers and throws it away.
#[derive(Debug, Default)]
struct Discard {
    rows: u64,
    bytes: u64,
}

#[async_trait]
impl RowSink for Discard {
    async fn columns(&mut self, _: Vec<ResultColumn>) -> ControlFlow<()> {
        ControlFlow::Continue(())
    }

    async fn rows(&mut self, rows: Vec<Vec<Value>>) -> ControlFlow<()> {
        self.rows += rows.len() as u64;
        for value in rows.iter().flatten() {
            if let Value::Text(t) = value {
                self.bytes += t.len() as u64;
            }
        }
        ControlFlow::Continue(())
    }
}

/// Streams the statement and returns how many rows and bytes of text went by.
pub async fn stream_and_discard(session: &dyn DbSession, sql: &str) -> (u64, u64) {
    let mut sink = Discard::default();
    match session.stream(QueryRequest::sql(sql), &mut sink).await {
        Ok(_) => (sink.rows, sink.bytes),
        Err(e) => panic!("streaming `{sql}` failed: {e}"),
    }
}
