//! The lines of a text, found by byte and by number.

use std::ops::Range;

/// Where each line of a text starts, the first one being 1.
pub(crate) struct Lines {
    starts: Vec<usize>,
    end: usize,
}

impl Lines {
    pub(crate) fn of(source: &[u8]) -> Self {
        let bytes = source.iter().enumerate();
        let breaks = bytes.filter(|(_, byte)| **byte == b'\n');
        let after = breaks.map(|(at, _)| at + 1);
        Self {
            starts: std::iter::once(0).chain(after).collect(),
            end: source.len(),
        }
    }

    /// The line byte `at` is on.
    pub(crate) fn line_of(&self, at: usize) -> usize {
        self.starts.partition_point(|start| *start <= at)
    }

    /// The first and the last line some of `bytes` are on.
    pub(crate) fn around(&self, bytes: &Range<usize>) -> (usize, usize) {
        let last = bytes.end.saturating_sub(1).max(bytes.start);
        (self.line_of(bytes.start), self.line_of(last))
    }

    /// The bytes of the line `number`.
    pub(crate) fn bytes(&self, number: usize) -> Range<usize> {
        let start = |index: usize| self.starts.get(index).copied().unwrap_or(self.end);
        start(number.saturating_sub(1))..start(number)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_found_by_byte_and_by_number() {
        let lines = Lines::of(b"one\ntwo\n\nfour");
        for (at, line) in [(0, 1), (3, 1), (4, 2), (8, 3), (9, 4), (99, 4)] {
            assert_eq!(lines.line_of(at), line, "byte {at}");
        }
        for (number, bytes) in [(1, 0..4), (2, 4..8), (3, 8..9), (4, 9..13), (5, 13..13)] {
            assert_eq!(lines.bytes(number), bytes, "line {number}");
        }
        for (bytes, around) in [
            (0..4, (1, 1)),
            (2..5, (1, 2)),
            (4..13, (2, 4)),
            (9..9, (4, 4)),
        ] {
            assert_eq!(lines.around(&bytes), around, "{bytes:?}");
        }
    }
}
