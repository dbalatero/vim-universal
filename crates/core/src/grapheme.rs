use icu_segmenter::GraphemeClusterSegmenter;

const CRLF: [u16; 2] = [b'\r' as u16, b'\n' as u16];

/// An offset measured in UTF-16 code units.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Utf16Offset(pub(crate) u64);

impl Utf16Offset {
    pub(crate) fn as_usize(self) -> usize {
        self.0 as usize
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ValidatedUtf16<'text>(&'text [u16]);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GraphemeError {
    InvalidUtf16,
    InvalidOrigin,
}

impl<'text> ValidatedUtf16<'text> {
    pub(crate) fn new(text: &'text [u16]) -> Result<Self, GraphemeError> {
        for decoded in char::decode_utf16(text.iter().copied()) {
            decoded.map_err(|_| GraphemeError::InvalidUtf16)?;
        }

        Ok(Self(text))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Grapheme<'text> {
    offset: Utf16Offset,
    text: ValidatedUtf16<'text>,
}

impl<'text> Grapheme<'text> {
    fn for_range(
        text: ValidatedUtf16<'text>,
        range: std::ops::Range<usize>,
    ) -> Self {
        Grapheme {
            text: ValidatedUtf16(&text.0[range.clone()]),
            offset: Utf16Offset(range.start as u64),
        }
    }

    pub(crate) fn offset(&self) -> Utf16Offset {
        self.offset
    }

    pub(crate) fn end_offset(&self) -> Utf16Offset {
        Utf16Offset(self.offset.0 + self.width() as u64)
    }

    pub(crate) fn text(&self) -> &'text [u16] {
        self.text.0
    }

    pub(crate) fn width(&self) -> usize {
        self.text().len()
    }

    pub(crate) fn first_char(&self) -> char {
        char::decode_utf16(self.text().iter().copied())
            .next()
            .expect("graphemes are non-empty")
            .expect("graphemes contain valid UTF-16")
    }
}

#[derive(Debug)]
pub(crate) struct GraphemeCursor<'text> {
    text: ValidatedUtf16<'text>,

    /// Absolute UTF-16 offsets of grapheme boundaries on the current line
    line_grapheme_boundaries: Vec<usize>,

    /// Current index into line_grapheme_boundaries
    column: usize,

    /// Whether to traverse the current line only, or the entire text
    current_line_only: bool,
}

impl<'text> GraphemeCursor<'text> {
    pub(crate) fn at(
        text: &'text [u16],
        origin: Utf16Offset,
    ) -> Result<Self, GraphemeError> {
        let text = ValidatedUtf16::new(text)?;

        Self::from_validated(text, origin)
    }

    pub(crate) fn from_validated(
        text: ValidatedUtf16<'text>,
        origin: Utf16Offset,
    ) -> Result<Self, GraphemeError> {
        // Validate our origin
        let origin_index = usize::try_from(origin.0)
            .map_err(|_| GraphemeError::InvalidOrigin)?;

        if origin_index > text.0.len() {
            return Err(GraphemeError::InvalidOrigin);
        }

        if origin_index > 0 && text.0[origin_index - 1..].starts_with(&CRLF) {
            return Err(GraphemeError::InvalidOrigin);
        }

        // Collect grapheme boundaries
        let mut line_grapheme_boundaries = Vec::new();

        Self::collect_line_boundaries(
            text,
            origin_index,
            &mut line_grapheme_boundaries,
        );

        // Find the origin's column in those boundaries
        let column = line_grapheme_boundaries
            .binary_search(&origin_index)
            .map_err(|_| GraphemeError::InvalidOrigin)?;

        Ok(Self {
            text,
            line_grapheme_boundaries,
            column,
            current_line_only: false,
        })
    }

    pub(crate) fn is_on_blank(&self) -> bool {
        self.current()
            .is_some_and(|g| matches!(g.first_char(), ' ' | '\t'))
    }

    pub(crate) fn is_at_eof(&self) -> bool {
        self.position().0 == self.text.0.len() as u64
    }

    pub(crate) fn is_at_beginning_of_line(&self) -> bool {
        self.column == 0
    }

    pub(crate) fn is_at_end_of_line(&self) -> bool {
        self.column == self.line_grapheme_boundaries.len() - 1
    }

    pub(crate) fn is_on_empty_line(&self) -> bool {
        self.line_grapheme_boundaries.len() == 1
    }

    pub(crate) fn current_line_only(mut self) -> Self {
        self.current_line_only = true;
        self
    }

    pub(crate) fn position(&self) -> Utf16Offset {
        Utf16Offset(self.line_grapheme_boundaries[self.column] as u64)
    }

    pub(crate) fn column(&self) -> usize {
        self.column
    }

    pub(crate) fn prev_boundary(&self) -> Option<usize> {
        self.line_grapheme_boundaries[..self.column]
            .last()
            .copied()
            .or_else(|| {
                if self.current_line_only {
                    None
                } else {
                    self.previous_line_end()
                }
            })
    }

    pub(crate) fn next_boundary(&self) -> Option<usize> {
        self.line_grapheme_boundaries
            .get(self.column + 1)
            .copied()
            .or_else(|| {
                if self.current_line_only {
                    None
                } else {
                    self.next_line_start()
                }
            })
    }

    pub(crate) fn move_to_line_start(&mut self) {
        self.move_to_column(0);
    }

    pub(crate) fn move_to_line_end(&mut self) {
        self.move_to_column(self.line_grapheme_boundaries.len() - 1);
    }

    pub(crate) fn move_to_column(&mut self, column: usize) {
        self.column = column.min(self.line_grapheme_boundaries.len() - 1);
    }

    pub(crate) fn move_up(&mut self, count: usize) -> bool {
        if self.current_line_only || count == 0 {
            return false;
        }

        let Some(mut destination) = self.previous_line_end() else {
            return false;
        };

        for _ in 1..count {
            let line = logical_line_range(self.text.0, destination);

            let Some(previous) = self.previous_line_end_before(line.start)
            else {
                break;
            };

            destination = previous;
        }

        Self::collect_line_boundaries(
            self.text,
            destination,
            &mut self.line_grapheme_boundaries,
        );

        self.column = 0;

        true
    }

    pub(crate) fn move_down(&mut self, count: usize) -> bool {
        if self.current_line_only || count == 0 {
            return false;
        }

        let Some(mut destination) = self.next_line_start() else {
            return false;
        };

        for _ in 1..count {
            let line = logical_line_range(self.text.0, destination);

            let Some(next) = self.next_line_start_after(line.end) else {
                break;
            };

            destination = next;
        }

        Self::collect_line_boundaries(
            self.text,
            destination,
            &mut self.line_grapheme_boundaries,
        );

        self.column = 0;

        true
    }

    fn next_line_start_after(&self, end: usize) -> Option<usize> {
        if end == self.text.0.len() {
            return None;
        }

        let width = if self.text.0[end..].starts_with(&CRLF) {
            2
        } else {
            1
        };

        Some(end + width)
    }

    pub(crate) fn current(&self) -> Option<Grapheme<'text>> {
        let start = self.line_grapheme_boundaries[self.column];
        let end = self.next_boundary()?;

        Some(Grapheme::for_range(self.text, start..end))
    }

    pub(crate) fn previous(&self) -> Option<Grapheme<'text>> {
        let start = self.prev_boundary()?;
        let end = self.line_grapheme_boundaries[self.column];

        Some(Grapheme::for_range(self.text, start..end))
    }

    pub(crate) fn advance(&mut self) -> bool {
        let Some(next) = self.next_boundary() else {
            return false;
        };

        if self.column + 1 < self.line_grapheme_boundaries.len() {
            // easy case - just move within the line
            self.column += 1;
        } else {
            Self::collect_line_boundaries(
                self.text,
                next,
                &mut self.line_grapheme_boundaries,
            );

            self.column = 0;
        }

        true
    }

    pub(crate) fn retreat(&mut self) -> bool {
        let Some(prev) = self.prev_boundary() else {
            return false;
        };

        if self.column > 0 {
            self.column -= 1;
        } else {
            Self::collect_line_boundaries(
                self.text,
                prev,
                &mut self.line_grapheme_boundaries,
            );

            self.column = self.line_grapheme_boundaries.len() - 1;
        }

        true
    }

    fn next_line_start(&self) -> Option<usize> {
        let end = self.line_grapheme_boundaries.last().copied()?;

        self.next_line_start_after(end)
    }

    fn previous_line_end(&self) -> Option<usize> {
        let start = self.line_grapheme_boundaries.first().copied()?;

        self.previous_line_end_before(start)
    }

    fn previous_line_end_before(&self, start: usize) -> Option<usize> {
        previous_line_end_before(self.text.0, start)
    }

    fn collect_line_boundaries(
        text: ValidatedUtf16<'text>,
        origin_index: usize,
        boundaries: &mut Vec<usize>,
    ) {
        // Find the logical line
        let line = logical_line_range(text.0, origin_index);

        boundaries.clear();
        boundaries.extend(
            GraphemeClusterSegmenter::new()
                .segment_utf16(&text.0[line.clone()])
                .map(|offset| line.start + offset),
        );
    }
}

/// Returns the logical line containing an already-validated origin.
/// Excludes CR/LF line endings.
pub(crate) fn logical_line_range(
    text: &[u16],
    origin: usize,
) -> std::ops::Range<usize> {
    // Match function for line break
    let is_line_break =
        |unit: &u16| *unit == u16::from(b'\n') || *unit == u16::from(b'\r');

    let line_start = text[..origin]
        .iter()
        .rposition(is_line_break)
        .map_or(0, |index| index + 1);

    let line_end = text[origin..]
        .iter()
        .position(is_line_break)
        .map_or(text.len(), |index| origin + index);

    line_start..line_end
}

pub(crate) fn previous_line_end_before(
    text: &[u16],
    start: usize,
) -> Option<usize> {
    if start == 0 {
        return None;
    }

    let width = if text[..start].ends_with(&CRLF) { 2 } else { 1 };

    Some(start - width)
}

#[cfg(test)]
mod tests {
    use super::*;

    mod validated_utf16 {
        use super::*;

        #[test]
        fn accepts_empty_text() {
            assert_eq!(ValidatedUtf16::new(&[]), Ok(ValidatedUtf16(&[])));
        }

        #[test]
        fn preserves_code_units_including_surrogate_pairs() {
            let text: Vec<u16> = "a😀e\u{301}".encode_utf16().collect();

            let validated = ValidatedUtf16::new(&text).unwrap();

            assert_eq!(validated.0, text.as_slice());
        }

        #[test]
        fn rejects_unpaired_surrogates_anywhere_in_the_text() {
            for text in [
                &[0xD800][..],
                &[0xDC00],
                &[0x0061, 0xD800, 0x0062],
                &[0xD83D, 0xDE00, 0xDC00],
            ] {
                let result = ValidatedUtf16::new(text);

                assert_eq!(
                    result,
                    Err(GraphemeError::InvalidUtf16),
                    "{text:?}"
                );
            }
        }
    }

    mod grapheme {
        use super::*;

        mod offset {
            use super::*;

            #[test]
            fn returns_the_utf16_start_in_the_original_text() {
                let text: Vec<u16> = "😀a".encode_utf16().collect();
                let grapheme = Grapheme {
                    offset: Utf16Offset(2),
                    text: ValidatedUtf16::new(&text[2..]).unwrap(),
                };

                assert_eq!(grapheme.offset(), Utf16Offset(2));
            }
        }

        mod text {
            use super::*;

            #[test]
            fn returns_the_entire_combining_sequence() {
                let text: Vec<u16> = "ae\u{301}b".encode_utf16().collect();
                let grapheme = Grapheme {
                    offset: Utf16Offset(1),
                    text: ValidatedUtf16::new(&text[1..3]).unwrap(),
                };

                assert_eq!(grapheme.text(), &[0x0065, 0x0301]);
            }
        }

        mod width {
            use super::*;

            #[test]
            fn counts_utf16_code_units() {
                for (input, width) in
                    [("a", 1), ("😀", 2), ("e\u{301}", 2), ("👩‍💻", 5)]
                {
                    let text: Vec<u16> = input.encode_utf16().collect();
                    let grapheme = Grapheme {
                        offset: Utf16Offset(0),
                        text: ValidatedUtf16::new(&text).unwrap(),
                    };

                    assert_eq!(grapheme.width(), width, "{input:?}");
                }
            }
        }

        mod first_char {
            use super::*;

            #[test]
            fn returns_the_first_unicode_scalar_of_a_grapheme() {
                for (input, expected) in [("e\u{301}", 'e'), ("👩‍💻", '👩')]
                {
                    let text: Vec<u16> = input.encode_utf16().collect();
                    let grapheme = Grapheme {
                        offset: Utf16Offset(0),
                        text: ValidatedUtf16::new(&text).unwrap(),
                    };

                    assert_eq!(grapheme.first_char(), expected, "{input:?}");
                }
            }
        }
    }

    mod grapheme_cursor {
        use super::*;

        fn assert_cursor(
            cursor: &GraphemeCursor<'_>,
            offset: u64,
            column: usize,
            current: Option<&str>,
        ) {
            assert_eq!(cursor.position(), Utf16Offset(offset));
            assert_eq!(cursor.column(), column);

            let actual = cursor.current().map(|grapheme| {
                assert_eq!(grapheme.offset(), Utf16Offset(offset));
                String::from_utf16(grapheme.text()).unwrap()
            });
            assert_eq!(actual.as_deref(), current);
        }

        #[test]
        fn rejects_malformed_utf16_even_after_the_origin() {
            let text = [0x0061, 0x000A, 0xD800];

            let result = GraphemeCursor::at(&text, Utf16Offset(0));

            assert_eq!(result.unwrap_err(), GraphemeError::InvalidUtf16);
        }

        #[test]
        fn rejects_origins_outside_the_text_or_inside_a_grapheme() {
            for (input, offset) in [
                ("abc", 4),
                ("", u64::MAX),
                ("a😀b", 2),
                ("e\u{301}", 1),
                ("👩‍💻", 2),
                ("ab\r\ncd", 3),
            ] {
                let text: Vec<u16> = input.encode_utf16().collect();

                let result = GraphemeCursor::at(&text, Utf16Offset(offset));

                assert_eq!(
                    result.unwrap_err(),
                    GraphemeError::InvalidOrigin,
                    "{input:?} at offset {offset}"
                );
            }
        }

        #[test]
        fn from_validated_uses_absolute_offsets_and_line_local_columns() {
            let text: Vec<u16> = "ab\na😀bc".encode_utf16().collect();
            let validated = ValidatedUtf16::new(&text).unwrap();

            let cursor =
                GraphemeCursor::from_validated(validated, Utf16Offset(6))
                    .unwrap();

            assert_cursor(&cursor, 6, 2, Some("b"));
            assert_eq!(cursor.prev_boundary(), Some(4));
            assert_eq!(cursor.next_boundary(), Some(7));
        }

        mod previous {
            use super::*;

            #[test]
            fn returns_the_whole_grapheme_without_moving() {
                let text: Vec<u16> = "e\u{301}😀\r\nx".encode_utf16().collect();

                for (origin, start, expected) in [
                    (2, 0, "e\u{301}"),
                    (4, 2, "😀"),
                    (6, 4, "\r\n"),
                    (7, 6, "x"),
                ] {
                    let cursor =
                        GraphemeCursor::at(&text, Utf16Offset(origin)).unwrap();

                    let previous = cursor.previous().unwrap();

                    assert_eq!(previous.offset(), Utf16Offset(start));
                    assert_eq!(
                        String::from_utf16(previous.text()).unwrap(),
                        expected
                    );
                    assert_eq!(cursor.position(), Utf16Offset(origin));
                }
            }

            #[test]
            fn respects_document_and_current_line_boundaries() {
                let text: Vec<u16> = "a\r\nb".encode_utf16().collect();
                let first = GraphemeCursor::at(&text, Utf16Offset(0)).unwrap();
                let second = GraphemeCursor::at(&text, Utf16Offset(3))
                    .unwrap()
                    .current_line_only();

                assert!(first.previous().is_none());
                assert!(second.previous().is_none());
            }
        }

        mod line_navigation {
            use super::*;

            #[test]
            fn columns_count_graphemes_and_clamp_at_the_line_ending() {
                let text: Vec<u16> = "x\na😀b\r\nc".encode_utf16().collect();
                let mut cursor =
                    GraphemeCursor::at(&text, Utf16Offset(3)).unwrap();

                cursor.move_to_line_start();
                assert_cursor(&cursor, 2, 0, Some("a"));

                cursor.move_to_column(2);
                assert_cursor(&cursor, 5, 2, Some("b"));

                cursor.move_to_line_end();
                assert_cursor(&cursor, 6, 3, Some("\r\n"));

                cursor.move_to_column(usize::MAX);
                assert_cursor(&cursor, 6, 3, Some("\r\n"));
            }

            #[test]
            fn counted_moves_cross_mixed_line_endings_and_reset_the_column() {
                let text: Vec<u16> = "ab\n😀\r\n\rcd".encode_utf16().collect();
                let mut cursor =
                    GraphemeCursor::at(&text, Utf16Offset(1)).unwrap();

                assert!(cursor.move_down(3));
                assert_cursor(&cursor, 8, 0, Some("c"));

                cursor.move_to_column(1);
                assert!(cursor.move_up(2));
                assert_cursor(&cursor, 3, 0, Some("😀"));

                assert!(cursor.move_down(1));
                cursor.move_to_column(9);
                assert_cursor(&cursor, 7, 0, Some("\r"));
            }

            #[test]
            fn oversized_counts_stop_at_the_first_or_last_available_line() {
                let text: Vec<u16> = "a\nb\r\n".encode_utf16().collect();
                let mut cursor =
                    GraphemeCursor::at(&text, Utf16Offset(2)).unwrap();

                assert!(cursor.move_down(9));
                assert!(!cursor.move_down(1));
                assert_cursor(&cursor, 5, 0, None);

                assert!(cursor.move_up(9));
                assert!(!cursor.move_up(1));
                assert_cursor(&cursor, 0, 0, Some("a"));
            }

            #[test]
            fn zero_count_and_line_restriction_preserve_the_cursor() {
                let text: Vec<u16> = "a\nbc\nd".encode_utf16().collect();
                let mut cursor =
                    GraphemeCursor::at(&text, Utf16Offset(3)).unwrap();

                assert!(!cursor.move_up(0));
                assert!(!cursor.move_down(0));
                assert_cursor(&cursor, 3, 1, Some("c"));

                let mut restricted = cursor.current_line_only();

                assert!(!restricted.move_up(1));
                assert!(!restricted.move_down(1));
                assert_cursor(&restricted, 3, 1, Some("c"));
            }
        }

        mod traversal {
            use super::*;

            #[test]
            fn walks_the_same_graphemes_in_both_directions() {
                let text: Vec<u16> =
                    "a👩‍💻\r\n\ne\u{301}\r".encode_utf16().collect();
                let mut cursor =
                    GraphemeCursor::at(&text, Utf16Offset(0)).unwrap();
                let steps = [
                    (0, 0, Some("a")),
                    (1, 1, Some("👩‍💻")),
                    (6, 2, Some("\r\n")),
                    (8, 0, Some("\n")),
                    (9, 0, Some("e\u{301}")),
                    (11, 1, Some("\r")),
                    (12, 0, None),
                ];

                for &(offset, column, current) in steps.iter().skip(1) {
                    assert!(cursor.advance());
                    assert_cursor(&cursor, offset, column, current);
                }

                for &(offset, column, current) in steps.iter().rev().skip(1) {
                    assert!(cursor.retreat());
                    assert_cursor(&cursor, offset, column, current);
                }
            }

            #[test]
            fn empty_document_blocks_both_directions() {
                let mut cursor =
                    GraphemeCursor::at(&[], Utf16Offset(0)).unwrap();

                assert!(!cursor.advance());
                assert!(!cursor.retreat());
                assert_cursor(&cursor, 0, 0, None);
            }
        }

        mod retreat {
            use super::*;

            #[test]
            fn stays_at_column_zero_at_the_start_of_the_document() {
                let text: Vec<u16> = "abc".encode_utf16().collect();
                let mut cursor =
                    GraphemeCursor::at(&text, Utf16Offset(0)).unwrap();

                assert_eq!(cursor.prev_boundary(), None);
                assert!(!cursor.retreat());
                assert_cursor(&cursor, 0, 0, Some("a"));
            }
        }

        mod advance {
            use super::*;

            #[test]
            fn reaches_eof_and_stays_there_until_retreat() {
                let text: Vec<u16> = "a😀".encode_utf16().collect();
                let mut cursor =
                    GraphemeCursor::at(&text, Utf16Offset(1)).unwrap();

                assert!(cursor.advance());
                assert_eq!(cursor.next_boundary(), None);
                assert!(!cursor.advance());
                assert_cursor(&cursor, 3, 2, None);

                assert!(cursor.retreat());
                assert_cursor(&cursor, 1, 1, Some("😀"));
            }
        }

        #[test]
        fn only_spaces_and_tabs_count_as_blanks() {
            for (input, expected) in [
                (" ", true),
                ("\t", true),
                ("a", false),
                ("\u{2003}", false),
                ("\r\n", false),
                ("", false),
            ] {
                let text: Vec<u16> = input.encode_utf16().collect();
                let cursor = GraphemeCursor::at(&text, Utf16Offset(0)).unwrap();

                assert_eq!(cursor.is_on_blank(), expected, "{input:?}");
            }
        }

        mod current_line_only {
            use super::*;

            #[test]
            fn moves_within_the_line_but_hides_both_line_breaks() {
                let text: Vec<u16> = "a\n😀\r\nb".encode_utf16().collect();
                let mut cursor = GraphemeCursor::at(&text, Utf16Offset(2))
                    .unwrap()
                    .current_line_only();

                assert_eq!(cursor.prev_boundary(), None);
                assert!(!cursor.retreat());
                assert_cursor(&cursor, 2, 0, Some("😀"));

                assert!(cursor.advance());
                assert_eq!(cursor.next_boundary(), None);
                assert!(!cursor.advance());
                assert_cursor(&cursor, 4, 1, None);

                assert!(cursor.retreat());
                assert_cursor(&cursor, 2, 0, Some("😀"));
            }

            #[test]
            fn cannot_leave_an_empty_line() {
                let text: Vec<u16> = "a\r\n\nb".encode_utf16().collect();
                let mut cursor = GraphemeCursor::at(&text, Utf16Offset(3))
                    .unwrap()
                    .current_line_only();

                assert!(!cursor.retreat());
                assert!(!cursor.advance());
                assert_cursor(&cursor, 3, 0, None);
            }
        }

        mod properties {
            use super::*;
            use proptest::prelude::*;

            fn text_and_origin()
            -> impl Strategy<Value = (Vec<u16>, Utf16Offset)> {
                any::<String>().prop_flat_map(|input| {
                    let text: Vec<u16> = input.encode_utf16().collect();
                    let boundaries: Vec<_> = GraphemeClusterSegmenter::new()
                        .segment_utf16(&text)
                        .map(|offset| Utf16Offset(offset as u64))
                        .collect();

                    (Just(text), prop::sample::select(boundaries))
                })
            }

            proptest! {
                #[test]
                fn advance_and_retreat_are_inverses((text, origin) in text_and_origin()) {
                    let mut cursor = GraphemeCursor::at(&text, origin).unwrap();

                    let before = cursor.position();

                    if cursor.advance() {
                        prop_assert!(cursor.retreat());
                        prop_assert_eq!(cursor.position(), before);
                    }
                }

                // Make line breaks common so we exercise line transitions.
                #[test]
                fn forward_traversal_matches_whole_document_segmentation(
                    input in r"(.|\r|\n|\r\n){0,64}"
                ) {
                    let text: Vec<u16> = input.encode_utf16().collect();
                    let boundaries = GraphemeClusterSegmenter::new()
                        .segment_utf16(&text);
                    let mut cursor = GraphemeCursor::at(&text, Utf16Offset(0)).unwrap();

                    // ICU includes the starting boundary at offset zero.
                    for offset in boundaries.skip(1) {
                        prop_assert!(cursor.advance());
                        prop_assert_eq!(cursor.position(), Utf16Offset(offset as u64));
                    }

                    prop_assert!(!cursor.advance());
                    prop_assert_eq!(cursor.position(), Utf16Offset(text.len() as u64));
                }
            }
        }
    }
}
