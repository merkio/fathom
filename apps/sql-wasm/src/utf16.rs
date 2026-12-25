//! Between byte offsets (Rust) and UTF-16 code units (JavaScript).

/// Where each character of a text starts, counted both ways.
pub struct Utf16Map {
    /// `(bytes, units)` at every character boundary, the end included.
    boundaries: Vec<(usize, usize)>,
}

impl Utf16Map {
    pub fn new(text: &str) -> Self {
        let mut boundaries = Vec::with_capacity(text.len() + 1);
        let mut units = 0;
        for (byte, c) in text.char_indices() {
            boundaries.push((byte, units));
            units += c.len_utf16();
        }
        boundaries.push((text.len(), units));
        Self { boundaries }
    }

    fn at(&self, found: Result<usize, usize>) -> (usize, usize) {
        // Inside a character (between the halves of a surrogate pair): its start.
        let index = found.unwrap_or_else(|next| next.saturating_sub(1));
        self.boundaries[index.min(self.boundaries.len() - 1)]
    }

    /// The byte offset of a UTF-16 offset; past the end is the end.
    pub fn byte(&self, units: usize) -> usize {
        self.at(self.boundaries.binary_search_by_key(&units, |b| b.1))
            .0
    }

    /// The UTF-16 offset of a byte offset.
    pub fn utf16(&self, byte: usize) -> usize {
        self.at(self.boundaries.binary_search_by_key(&byte, |b| b.0))
            .1
    }

    pub fn range(&self, bytes: &std::ops::Range<usize>) -> std::ops::Range<usize> {
        self.utf16(bytes.start)..self.utf16(bytes.end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_round_trip_with_surrogate_pairs_and_combining_marks() {
        // a, é (2 bytes, 1 unit), e + combining acute (1 + 2 bytes, 2 units), emoji
        // (4 bytes, 2 units), z.
        let text = "a\u{e9}e\u{301}\u{1F600}z";
        let map = Utf16Map::new(text);
        for (byte, units) in [(0, 0), (1, 1), (3, 2), (4, 3), (6, 4), (10, 6), (11, 7)] {
            assert_eq!(map.utf16(byte), units, "byte {byte}");
            assert_eq!(map.byte(units), byte, "unit {units}");
        }
        // Between the two halves of the emoji, and inside a character.
        assert_eq!(map.byte(5), 6);
        assert_eq!(map.utf16(8), 4);
        assert_eq!((map.byte(99), map.utf16(99)), (11, 7));
        assert_eq!(Utf16Map::new("").byte(3), 0);
    }
}
