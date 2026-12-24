//! What `psql` is fed when a plain dump is restored.
//!
//! The dump comes after `\restrict <key>`, so `psql` obeys none of its backslash commands (the
//! key is random, so the dump cannot lift the restriction), and inside a transaction whose
//! `COMMIT` is only sent once the whole file was read and checked: an input that stops early
//! leaves nothing behind.
//!
//! `pg_dump` wraps its own output in `\restrict` too, which would be refused inside ours, so
//! those two lines are taken out: the one in the header, and the one with the same key later.

use async_trait::async_trait;
use ports::{BackupError, ByteSource};

/// The dump's `\restrict` line is looked for this far into the file.
const HEADER: usize = 16 * 1024;
const RESTRICT: &[u8] = b"\\restrict ";

pub(super) struct Restricted<'a> {
    input: &'a mut dyn ByteSource,
    /// Sent before anything else.
    preamble: Option<Vec<u8>>,
    /// Read and not yet passed on.
    held: Vec<u8>,
    /// The line that ends the dump's own restriction, with the newline before it.
    closing: Option<Vec<u8>>,
    header_done: bool,
    ended: bool,
}

impl<'a> Restricted<'a> {
    pub fn new(input: &'a mut dyn ByteSource, key: &str) -> Self {
        Self {
            input,
            preamble: Some(format!("\\restrict {key}\nBEGIN;\n").into_bytes()),
            held: Vec::new(),
            closing: None,
            header_done: false,
            ended: false,
        }
    }

    /// Takes the dump's `\restrict` line out of its header: only comments and blank lines may
    /// come before it. `complete`: there is no more input.
    fn strip_header(&mut self, complete: bool) {
        let mut at = 0;
        while let Some(length) = self.held[at..].iter().position(|b| *b == b'\n') {
            let line = &self.held[at..at + length];
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if let Some(key) = line.strip_prefix(RESTRICT) {
                if !key.is_empty() && key.iter().all(u8::is_ascii_alphanumeric) {
                    let mut closing = b"\n\\unrestrict ".to_vec();
                    closing.extend_from_slice(key);
                    closing.push(b'\n');
                    self.closing = Some(closing);
                    self.held.drain(at..=at + length);
                }
                self.header_done = true;
                return;
            }
            if !(line.is_empty() || line.starts_with(b"--")) {
                self.header_done = true;
                return;
            }
            at += length + 1;
        }
        if complete || self.held.len() >= HEADER {
            self.header_done = true;
        }
    }

    /// What can be passed on now.
    fn ready(&mut self) -> Vec<u8> {
        let mut keep = 0;
        if let Some(closing) = &self.closing {
            if let Some(at) = self.held.windows(closing.len()).position(|w| w == closing) {
                // Keep the newline before it.
                self.held.drain(at + 1..at + closing.len());
                self.closing = None;
            } else if !self.ended {
                // It may be split between two pieces.
                keep = closing.len() - 1;
            }
        }
        let pass = self.held.len().saturating_sub(keep);
        self.held.drain(..pass).collect()
    }
}

#[async_trait]
impl ByteSource for Restricted<'_> {
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, BackupError> {
        if let Some(preamble) = self.preamble.take() {
            return Ok(Some(preamble));
        }
        while !self.ended {
            match self.input.next_chunk().await? {
                Some(chunk) => self.held.extend(chunk),
                None => self.ended = true,
            }
            if !self.header_done {
                self.strip_header(self.ended);
                if !self.header_done {
                    continue;
                }
            }
            let mut out = self.ready();
            if self.ended {
                out.extend_from_slice(b"\nCOMMIT;\n");
            }
            if !out.is_empty() {
                return Ok(Some(out));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;

    struct Pieces(Vec<Result<Vec<u8>, BackupError>>);

    #[async_trait]
    impl ByteSource for Pieces {
        async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, BackupError> {
            if self.0.is_empty() {
                Ok(None)
            } else {
                self.0.remove(0).map(Some)
            }
        }
    }

    fn feed(dump: &str, piece: usize) -> String {
        let mut input = Pieces(
            dump.as_bytes()
                .chunks(piece)
                .map(|c| Ok(c.to_vec()))
                .collect(),
        );
        let mut restricted = Restricted::new(&mut input, "OURKEY");
        let mut out = Vec::new();
        while let Some(chunk) = block_on(restricted.next_chunk()).expect("read") {
            out.extend(chunk);
        }
        String::from_utf8(out).expect("utf8")
    }

    const DUMP: &str = "--\n-- PostgreSQL database dump\n--\n\n\\restrict abc123\n\n-- x\nSET a = 1;\n\
                        COPY t (a) FROM stdin;\n\\restrict not-a-command\n\\.\n\n\
                        \\unrestrict abc123\n\n";

    #[test]
    fn only_the_dumps_own_restriction_is_taken_out_however_it_is_cut() {
        for piece in [1, 2, 7, 19, 64, 100_000] {
            let out = feed(DUMP, piece);
            assert_eq!(
                out,
                "\\restrict OURKEY\nBEGIN;\n--\n-- PostgreSQL database dump\n--\n\n\n-- x\n\
                 SET a = 1;\nCOPY t (a) FROM stdin;\n\\restrict not-a-command\n\\.\n\n\n\nCOMMIT;\n",
                "pieces of {piece}"
            );
        }
    }

    #[test]
    fn later_commands_stay_for_psql_to_refuse() {
        let out = feed("SELECT 1;\n\\restrict a\n\\! touch x\n\\unrestrict a\n", 5);
        assert!(out.contains("\\! touch x"));
        assert!(out.contains("\\unrestrict a"), "not ours to remove: {out}");
    }

    #[test]
    fn a_source_that_fails_never_gets_its_commit() {
        let mut input = Pieces(vec![
            Ok(b"INSERT INTO t VALUES (1);\n".to_vec()),
            Err(BackupError::Corrupt("cut".into())),
        ]);
        let mut restricted = Restricted::new(&mut input, "K");
        let mut out = Vec::new();
        let err = loop {
            match block_on(restricted.next_chunk()) {
                Ok(Some(chunk)) => out.extend(chunk),
                Ok(None) => unreachable!("the source failed"),
                Err(e) => break e,
            }
        };
        assert_eq!(err, BackupError::Corrupt("cut".into()));
        assert!(!String::from_utf8_lossy(&out).contains("COMMIT"));
    }
}
