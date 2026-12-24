//! The data file of a backup, as the engines see it: written and read in pieces, compressed
//! where the format says so, counted and checksummed.

use std::io::Write;

use async_trait::async_trait;
use flate2::Compression;
use flate2::write::{GzDecoder, GzEncoder};
use sha2::{Digest, Sha256};

use crate::ports::{
    BackupError, ByteSink, ByteSource, Cancellation, FileReader, FileStorageError, FileWriter,
};

/// Compressed input is unpacked this much at a time, so that even a file crafted to expand a
/// thousandfold needs little memory.
const UNPACK_STEP: usize = 4 * 1024;
/// About how much a source hands out at a time.
const PIECE: usize = 64 * 1024;

/// Receives the number of bytes of the data file handled so far.
pub type Progress<'a> = dyn FnMut(u64) + Send + 'a;

/// What ended up in storage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    pub size: u64,
    pub sha256: String,
}

fn files(e: FileStorageError) -> BackupError {
    BackupError::Io(e.to_string())
}

fn hex(hash: Sha256) -> String {
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

pub struct StorageSink<'a> {
    writer: Box<dyn FileWriter>,
    gzip: Option<GzEncoder<Vec<u8>>>,
    hash: Sha256,
    size: u64,
    cancel: &'a dyn Cancellation,
    progress: &'a mut Progress<'a>,
}

impl<'a> StorageSink<'a> {
    pub fn new(
        writer: Box<dyn FileWriter>,
        gzip: bool,
        cancel: &'a dyn Cancellation,
        progress: &'a mut Progress<'a>,
    ) -> Self {
        Self {
            writer,
            gzip: gzip.then(|| GzEncoder::new(Vec::new(), Compression::fast())),
            hash: Sha256::new(),
            size: 0,
            cancel,
            progress,
        }
    }

    async fn put(&mut self, data: &[u8]) -> Result<(), BackupError> {
        if data.is_empty() {
            return Ok(());
        }
        self.hash.update(data);
        self.size += data.len() as u64;
        self.writer.write(data).await.map_err(files)?;
        (self.progress)(self.size);
        Ok(())
    }

    /// Ends the file. Nothing is visible in storage before this.
    pub async fn finish(mut self) -> Result<(String, Stored), BackupError> {
        if let Some(gzip) = self.gzip.take() {
            let rest = gzip.finish().map_err(|e| BackupError::Io(e.to_string()));
            match rest {
                Ok(rest) => {
                    if let Err(e) = self.put(&rest).await {
                        let _ = self.writer.abort().await;
                        return Err(e);
                    }
                }
                Err(e) => {
                    let _ = self.writer.abort().await;
                    return Err(e);
                }
            }
        }
        let stored = Stored {
            size: self.size,
            sha256: hex(self.hash),
        };
        let location = self.writer.finish().await.map_err(files)?;
        Ok((location, stored))
    }

    /// Discards the file.
    pub async fn abort(self) {
        let _ = self.writer.abort().await;
    }
}

#[async_trait]
impl ByteSink for StorageSink<'_> {
    async fn write(&mut self, data: &[u8]) -> Result<(), BackupError> {
        if self.cancel.is_cancelled() {
            return Err(BackupError::Cancelled);
        }
        if self.gzip.is_none() {
            return self.put(data).await;
        }
        for piece in data.chunks(PIECE) {
            let Some(gzip) = self.gzip.as_mut() else {
                break;
            };
            gzip.write_all(piece)
                .map_err(|e| BackupError::Io(e.to_string()))?;
            let packed = std::mem::take(gzip.get_mut());
            self.put(&packed).await?;
        }
        // Also when the compressor still holds everything: the backup is moving.
        (self.progress)(self.size);
        Ok(())
    }
}

/// Reads a data file and reports its end only if it is exactly what the manifest says.
pub struct StorageSource<'a> {
    reader: Box<dyn FileReader>,
    gzip: Option<GzDecoder<Vec<u8>>>,
    /// Read from storage and not yet unpacked, from `at`.
    pending: Vec<u8>,
    at: usize,
    hash: Sha256,
    size: u64,
    expected: Stored,
    ended: bool,
    cancel: &'a dyn Cancellation,
    progress: &'a mut Progress<'a>,
}

fn damaged(why: &str) -> BackupError {
    BackupError::Corrupt(format!(
        "The backup file is damaged or was changed: {why}. It was not fully restored."
    ))
}

impl<'a> StorageSource<'a> {
    pub fn new(
        reader: Box<dyn FileReader>,
        gzip: bool,
        expected: Stored,
        cancel: &'a dyn Cancellation,
        progress: &'a mut Progress<'a>,
    ) -> Self {
        Self {
            reader,
            gzip: gzip.then(|| GzDecoder::new(Vec::new())),
            pending: Vec::new(),
            at: 0,
            hash: Sha256::new(),
            size: 0,
            expected,
            ended: false,
            cancel,
            progress,
        }
    }

    /// The next piece of the stored file, counted and hashed.
    async fn stored_chunk(&mut self) -> Result<Option<Vec<u8>>, BackupError> {
        if self.cancel.is_cancelled() {
            return Err(BackupError::Cancelled);
        }
        let Some(chunk) = self.reader.next_chunk().await.map_err(files)? else {
            return Ok(None);
        };
        self.hash.update(&chunk);
        self.size += chunk.len() as u64;
        if self.size > self.expected.size {
            return Err(damaged("it is larger than the manifest says"));
        }
        (self.progress)(self.size);
        Ok(Some(chunk))
    }

    fn verify(&mut self) -> Result<(), BackupError> {
        if self.size != self.expected.size {
            return Err(damaged("it is shorter than the manifest says"));
        }
        let sha256 = hex(std::mem::take(&mut self.hash));
        if !sha256.eq_ignore_ascii_case(&self.expected.sha256) {
            return Err(damaged("its SHA-256 does not match the manifest"));
        }
        Ok(())
    }

    /// Reads the whole file only to check it, before anything is changed.
    pub async fn check(mut self) -> Result<(), BackupError> {
        while self.stored_chunk().await?.is_some() {}
        self.verify()
    }
}

#[async_trait]
impl ByteSource for StorageSource<'_> {
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, BackupError> {
        if self.ended {
            return Ok(None);
        }
        loop {
            if self.at < self.pending.len() {
                let end = self.pending.len().min(self.at + UNPACK_STEP);
                let step = &self.pending[self.at..end];
                self.at = end;
                let Some(gzip) = self.gzip.as_mut() else {
                    continue;
                };
                gzip.write_all(step)
                    .and_then(|()| gzip.flush())
                    .map_err(|_| damaged("it is not valid gzip"))?;
                if gzip.get_ref().len() >= PIECE {
                    return Ok(Some(std::mem::take(gzip.get_mut())));
                }
                continue;
            }
            match self.stored_chunk().await? {
                Some(chunk) if self.gzip.is_none() => return Ok(Some(chunk)),
                Some(chunk) => {
                    self.pending = chunk;
                    self.at = 0;
                }
                None => {
                    self.verify()?;
                    self.ended = true;
                    let rest = match self.gzip.take() {
                        Some(gzip) => gzip.finish().map_err(|_| damaged("it ends early"))?,
                        None => Vec::new(),
                    };
                    return Ok((!rest.is_empty()).then_some(rest));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex, PoisonError};

    use futures::executor::block_on;

    use super::*;
    use crate::usecases::CancelSignal;

    #[derive(Default, Clone)]
    struct File(Arc<Mutex<Vec<u8>>>);

    #[async_trait]
    impl FileWriter for File {
        async fn write(&mut self, data: &[u8]) -> Result<(), FileStorageError> {
            let mut file = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            file.extend_from_slice(data);
            Ok(())
        }
        async fn finish(self: Box<Self>) -> Result<String, FileStorageError> {
            Ok("mem".into())
        }
        async fn abort(self: Box<Self>) -> Result<(), FileStorageError> {
            Ok(())
        }
    }

    struct Reading(Vec<u8>, usize);

    #[async_trait]
    impl FileReader for Reading {
        async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, FileStorageError> {
            let end = self.0.len().min(self.1 + 10_000);
            let chunk = self.0[self.1..end].to_vec();
            self.1 = end;
            Ok((!chunk.is_empty()).then_some(chunk))
        }
    }

    fn data() -> Vec<u8> {
        // Compressible and not: both kinds of stretch.
        (0..2_000_000u32)
            .map(|i| {
                if i % 100_000 < 50_000 {
                    0
                } else {
                    (i.wrapping_mul(2_654_435_761) >> 13) as u8
                }
            })
            .collect()
    }

    fn write(data: &[u8], gzip: bool) -> (Vec<u8>, Stored) {
        let file = File::default();
        let cancel = CancelSignal::default();
        let mut progress = |_| {};
        let mut sink = StorageSink::new(Box::new(file.clone()), gzip, &cancel, &mut progress);
        for chunk in data.chunks(300_000) {
            block_on(sink.write(chunk)).expect("write");
        }
        let (_, stored) = block_on(sink.finish()).expect("finish");
        let bytes = file.0.lock().expect("lock").clone();
        (bytes, stored)
    }

    fn read(bytes: Vec<u8>, gzip: bool, expected: Stored) -> Result<Vec<u8>, BackupError> {
        let cancel = CancelSignal::default();
        let mut progress = |_| {};
        let mut source = StorageSource::new(
            Box::new(Reading(bytes, 0)),
            gzip,
            expected,
            &cancel,
            &mut progress,
        );
        let mut out = Vec::new();
        while let Some(chunk) = block_on(source.next_chunk())? {
            out.extend(chunk);
        }
        Ok(out)
    }

    #[test]
    fn what_is_written_reads_back_compressed_or_not() {
        let data = data();
        for gzip in [false, true] {
            let (bytes, stored) = write(&data, gzip);
            assert_eq!(stored.size, bytes.len() as u64);
            assert_eq!(gzip, bytes.len() < data.len());
            assert!(read(bytes, gzip, stored).expect("read") == data);
        }
    }

    #[test]
    fn a_changed_truncated_or_extended_file_never_reaches_its_end() {
        let data = data();
        for gzip in [false, true] {
            let (bytes, stored) = write(&data, gzip);
            let mut flipped = bytes.clone();
            flipped[bytes.len() / 2] ^= 1;
            let shorter = bytes[..bytes.len() - 1].to_vec();
            let mut longer = bytes.clone();
            longer.push(0);
            for bad in [flipped, shorter, longer] {
                let err = read(bad, gzip, stored.clone()).expect_err("damaged");
                assert!(matches!(err, BackupError::Corrupt(_)), "{err:?}");
            }
        }
    }
}
