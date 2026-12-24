//! Takes the `USE` of the dumped database out of a `--databases` dump, so that it restores into
//! whichever database it is given. Only whole lines that are exactly that statement: values
//! never hold a raw newline.

use async_trait::async_trait;
use ports::{BackupError, ByteSink};

pub(super) struct WithoutUse<'a> {
    out: &'a mut dyn ByteSink,
    /// The line, with the newline before it.
    line: Vec<u8>,
    held: Vec<u8>,
}

impl<'a> WithoutUse<'a> {
    pub fn new(out: &'a mut dyn ByteSink, quoted_database: &str) -> Self {
        Self {
            out,
            line: format!("\nUSE {quoted_database};\n").into_bytes(),
            held: Vec::new(),
        }
    }

    pub async fn finish(&mut self) -> Result<(), BackupError> {
        let rest = std::mem::take(&mut self.held);
        self.out.write(&rest).await
    }
}

#[async_trait]
impl ByteSink for WithoutUse<'_> {
    async fn write(&mut self, data: &[u8]) -> Result<(), BackupError> {
        self.held.extend_from_slice(data);
        let mut from = 0;
        while let Some(at) = self.held[from..]
            .windows(self.line.len())
            .position(|w| w == self.line)
        {
            // Keep the newline before it.
            from += at;
            self.held.drain(from + 1..from + self.line.len());
        }
        // The line may be split between two pieces.
        let pass = self.held.len().saturating_sub(self.line.len() - 1);
        self.out.write(&self.held[..pass]).await?;
        self.held.drain(..pass);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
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

    #[test]
    fn only_the_use_lines_go_however_the_dump_is_cut() {
        let dump = "-- x\nUSE `a\"b`;\nINSERT INTO t VALUES ('USE `a\"b`;');\n\nUSE `a\"b`;\n\
                    USE `other`;\n";
        let expected = "-- x\nINSERT INTO t VALUES ('USE `a\"b`;');\n\nUSE `other`;\n";
        for size in [1, 3, 10, 1000] {
            let mut out = Memory::default();
            let mut filter = WithoutUse::new(&mut out, "`a\"b`");
            block_on(async {
                for piece in dump.as_bytes().chunks(size) {
                    filter.write(piece).await?;
                }
                filter.finish().await
            })
            .expect("write");
            assert_eq!(
                String::from_utf8_lossy(&out.0),
                expected,
                "pieces of {size}"
            );
        }
    }
}
