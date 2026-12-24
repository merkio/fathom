//! The backup file: a magic word, then for each object a header (JSON) with its definition and,
//! when it holds data, that data in the server's Native format as length-prefixed pieces ended
//! by an empty one. A last header says the file is complete.

use ports::{BackupError, ByteSink, ByteSource};
use serde::{Deserialize, Serialize};

const MAGIC: &[u8] = b"FATHOMCH1\n";
/// A definition longer than this is not believed.
const MAX_HEADER: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ObjectKind {
    Table,
    Dictionary,
    View,
    /// A materialized view with a table of its own.
    MaterializedView,
    /// A materialized view that writes into another table.
    ViewTo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Header {
    pub name: String,
    pub kind: ObjectKind,
    pub create: String,
    /// The columns the data holds, in order; empty when no data follows.
    pub columns: Vec<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Record {
    Object(Header),
    End { end: bool },
}

pub(super) async fn start(out: &mut dyn ByteSink) -> Result<(), BackupError> {
    out.write(MAGIC).await
}

async fn record(out: &mut dyn ByteSink, record: &Record) -> Result<(), BackupError> {
    let bytes = serde_json::to_vec(record).map_err(|e| BackupError::Io(e.to_string()))?;
    let length = u32::try_from(bytes.len())
        .map_err(|_| BackupError::Unsupported("a definition is too large".into()))?;
    out.write(&length.to_le_bytes()).await?;
    out.write(&bytes).await
}

pub(super) async fn object(out: &mut dyn ByteSink, header: &Header) -> Result<(), BackupError> {
    record(out, &Record::Object(header.clone())).await
}

/// A piece of the current object's data.
pub(super) async fn piece(out: &mut dyn ByteSink, data: &[u8]) -> Result<(), BackupError> {
    for part in data.chunks(1 << 24) {
        out.write(&u32::try_from(part.len()).unwrap_or(0).to_le_bytes())
            .await?;
        out.write(part).await?;
    }
    Ok(())
}

pub(super) async fn end_data(out: &mut dyn ByteSink) -> Result<(), BackupError> {
    out.write(&0u32.to_le_bytes()).await
}

pub(super) async fn finish(out: &mut dyn ByteSink) -> Result<(), BackupError> {
    record(out, &Record::End { end: true }).await
}

fn damaged() -> BackupError {
    BackupError::Corrupt("The backup is not a complete ClickHouse archive.".into())
}

pub(super) struct Reader<'a> {
    input: &'a mut dyn ByteSource,
    buffer: Vec<u8>,
    at: usize,
    /// What is left of the current piece of data.
    piece: usize,
}

impl<'a> Reader<'a> {
    pub async fn new(input: &'a mut dyn ByteSource) -> Result<Self, BackupError> {
        let mut reader = Self {
            input,
            buffer: Vec::new(),
            at: 0,
            piece: 0,
        };
        if reader.take(MAGIC.len()).await? != MAGIC {
            return Err(damaged());
        }
        Ok(reader)
    }

    async fn fill(&mut self) -> Result<(), BackupError> {
        let chunk = self.input.next_chunk().await?.ok_or_else(damaged)?;
        self.buffer.drain(..self.at);
        self.at = 0;
        self.buffer.extend_from_slice(&chunk);
        Ok(())
    }

    async fn take(&mut self, n: usize) -> Result<Vec<u8>, BackupError> {
        while self.buffer.len() - self.at < n {
            self.fill().await?;
        }
        let out = self.buffer[self.at..self.at + n].to_vec();
        self.at += n;
        Ok(out)
    }

    async fn length(&mut self) -> Result<usize, BackupError> {
        let bytes = self.take(4).await?;
        let bytes: [u8; 4] = bytes.try_into().map_err(|_| damaged())?;
        usize::try_from(u32::from_le_bytes(bytes)).map_err(|_| damaged())
    }

    /// The next object, or `None` at the end of a complete archive. All data of the previous
    /// one must have been read.
    pub async fn object(&mut self) -> Result<Option<Header>, BackupError> {
        let length = self.length().await?;
        if length > MAX_HEADER {
            return Err(damaged());
        }
        let bytes = self.take(length).await?;
        match serde_json::from_slice(&bytes).map_err(|_| damaged())? {
            Record::Object(header) => Ok(Some(header)),
            Record::End { .. } => {
                // The source checks the file as it reaches its end.
                if self.at < self.buffer.len() || self.input.next_chunk().await?.is_some() {
                    return Err(damaged());
                }
                Ok(None)
            }
        }
    }

    /// More of the current object's data; `None` when it is all read.
    pub async fn data(&mut self) -> Result<Option<Vec<u8>>, BackupError> {
        if self.piece == 0 {
            self.piece = self.length().await?;
            if self.piece == 0 {
                return Ok(None);
            }
        }
        if self.at == self.buffer.len() {
            self.fill().await?;
        }
        let n = self.piece.min(self.buffer.len() - self.at);
        self.piece -= n;
        self.take(n).await.map(Some)
    }
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use futures::executor::block_on;

    use super::*;

    #[derive(Default)]
    struct Memory(Vec<u8>);

    #[async_trait]
    impl ByteSink for Memory {
        async fn write(&mut self, data: &[u8]) -> Result<(), BackupError> {
            self.0.extend_from_slice(data);
            Ok(())
        }
    }

    struct Pieces(Vec<u8>, usize);

    #[async_trait]
    impl ByteSource for Pieces {
        async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, BackupError> {
            let n = self.1.min(self.0.len());
            Ok((n > 0).then(|| self.0.drain(..n).collect()))
        }
    }

    fn header(name: &str, columns: &[&str]) -> Header {
        Header {
            name: name.into(),
            kind: ObjectKind::Table,
            create: "CREATE TABLE x".into(),
            columns: columns.iter().map(|c| (*c).to_owned()).collect(),
        }
    }

    fn archive() -> Vec<u8> {
        let mut out = Memory::default();
        block_on(async {
            start(&mut out).await?;
            object(&mut out, &header("a", &["x"])).await?;
            piece(&mut out, b"0123456789").await?;
            piece(&mut out, b"").await?;
            piece(&mut out, b"abc").await?;
            end_data(&mut out).await?;
            object(&mut out, &header("b", &[])).await?;
            finish(&mut out).await
        })
        .expect("write");
        out.0
    }

    fn read(bytes: Vec<u8>, size: usize) -> Result<Vec<(String, Vec<u8>)>, BackupError> {
        let mut input = Pieces(bytes, size);
        block_on(async {
            let mut reader = Reader::new(&mut input).await?;
            let mut out = Vec::new();
            while let Some(header) = reader.object().await? {
                let mut data = Vec::new();
                if !header.columns.is_empty() {
                    while let Some(more) = reader.data().await? {
                        data.extend(more);
                    }
                }
                out.push((header.name, data));
            }
            Ok(out)
        })
    }

    #[test]
    fn what_is_written_reads_back_in_pieces_of_any_size() {
        for size in [1, 3, 11, 10_000] {
            assert_eq!(
                read(archive(), size).expect("read"),
                [
                    ("a".to_owned(), b"0123456789abc".to_vec()),
                    ("b".to_owned(), Vec::new())
                ],
                "pieces of {size}"
            );
        }
    }

    #[test]
    fn an_incomplete_or_longer_archive_is_refused() {
        let whole = archive();
        for cut in [0, 5, 20, whole.len() - 1] {
            assert!(read(whole[..cut].to_vec(), 7).is_err(), "cut at {cut}");
        }
        let mut longer = whole;
        longer.push(1);
        assert!(read(longer, 7).is_err());
    }
}
