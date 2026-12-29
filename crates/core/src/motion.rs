//! Shared motion ranges, search policies, and operator normalization.

mod find;
mod line;
mod line_edit;
mod quote;
mod word;

pub(crate) use find::{FindDirection, FindLanding, find_char_position};
pub(crate) use line::{
    LineMotion, PreferredColumn, caret_grapheme_column, line_motion_range,
    normal_cursor_position,
};
pub(crate) use line_edit::{
    current_lines_range, plan_line_change, plan_line_deletion,
};
pub(crate) use quote::{QuoteTextObject, inner_quote_range};
pub(crate) use word::{
    WordEndSearch, WordForwardSearch, inner_word_range, word_backward_position,
    word_end_position, word_forward_position,
};

use icu_segmenter::GraphemeClusterSegmenter;
use std::ops::Range;

use crate::field_session::protocol::VisualSelection;
use crate::grapheme::{
    GraphemeError, Utf16Offset, logical_line_range, previous_line_end_before,
};
use crate::motion::line_edit::line_contents;

const CRLF: [u16; 2] = [b'\r' as u16, b'\n' as u16];

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum WordMotionError {
    InvalidUtf16,
    InvalidOrigin,
    InvalidCount,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum LineMotionError {
    InvalidUtf16,
    InvalidOrigin,
    InvalidCount,
}

impl From<GraphemeError> for LineMotionError {
    fn from(error: GraphemeError) -> Self {
        match error {
            GraphemeError::InvalidUtf16 => Self::InvalidUtf16,
            GraphemeError::InvalidOrigin => Self::InvalidOrigin,
        }
    }
}

impl From<GraphemeError> for WordMotionError {
    fn from(error: GraphemeError) -> Self {
        match error {
            GraphemeError::InvalidUtf16 => Self::InvalidUtf16,
            GraphemeError::InvalidOrigin => Self::InvalidOrigin,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CursorPolicy {
    /// Clamp to the last grapheme of a nonempty line.
    OnCharacter,

    /// Allow the cursor at the boundary after the last grapheme.
    AllowPastEnd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MotionEndpoint {
    Inclusive,
    Exclusive,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum MotionRangeKind {
    Characterwise(MotionEndpoint),
    Linewise,
}

impl MotionRangeKind {
    pub(crate) fn char_inclusive() -> Self {
        MotionRangeKind::Characterwise(MotionEndpoint::Inclusive)
    }

    pub(crate) fn char_exclusive() -> Self {
        MotionRangeKind::Characterwise(MotionEndpoint::Exclusive)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct MotionRange {
    pub(crate) origin: Utf16Offset,
    pub(crate) destination: Utf16Offset,
    pub(crate) kind: MotionRangeKind,
}

/// Both ranges use half-open UTF-16 offsets in the original snapshot.
pub(crate) struct DeletionPlan {
    /// Text the host removes, including any necessary line separator.
    pub(crate) delete_range: Range<usize>,
    /// Text to save, including indentation preserved by a linewise change.
    pub(crate) register_range: Range<usize>,
    pub(crate) caret_after_deletion: Option<Utf16Offset>,
}

fn is_blank(unit: u16) -> bool {
    unit == u16::from(b' ') || unit == u16::from(b'\t')
}

impl MotionRange {
    /// Returns the range of text to save in the register. Start at the first
    /// UTF-16 offset and stop just before the second.
    ///
    /// Characterwise motions include the last grapheme only for an inclusive
    /// endpoint. Linewise motions include indentation and internal line breaks
    /// but exclude the final line ending.
    ///
    /// For example, in `one\n|two`, both `yy` and `dd` save `two` (4..7),
    /// even though `dd` removes `\ntwo` (3..7) from the field.
    pub(crate) fn register_range(&self, text: &[u16]) -> Range<usize> {
        match self.kind {
            MotionRangeKind::Characterwise(endpoint) => characterwise_range(
                text,
                self.origin,
                self.destination,
                endpoint,
            ),
            MotionRangeKind::Linewise => line_contents(text, self),
        }
    }

    pub(crate) fn start(&self) -> Utf16Offset {
        self.origin.min(self.destination)
    }

    pub(crate) fn end(&self) -> Utf16Offset {
        self.origin.max(self.destination)
    }

    pub(crate) fn normalize_for_operator(self, text: &[u16]) -> Self {
        if self.kind != MotionRangeKind::char_exclusive() {
            return self;
        }

        let start = self.start().as_usize();
        let end = self.end().as_usize();

        let end_line = logical_line_range(text, end);
        if start >= end_line.start || end != end_line.start {
            return self;
        }

        // At this point we're on a multiline exclusion motion ending on column
        // 0
        let start_line = logical_line_range(text, start);
        let prefix = &text[start_line.start..start];

        let is_linewise = prefix.iter().copied().all(is_blank);
        let previous_end = previous_line_end_before(text, end)
            .expect("multiline motion must have a previous line");

        Self {
            origin: Utf16Offset(start as u64),
            destination: Utf16Offset(previous_end as u64),
            kind: if is_linewise {
                MotionRangeKind::Linewise
            } else {
                MotionRangeKind::char_exclusive()
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextObjectSearch {
    At(Utf16Offset),
    Extend(VisualSelection),
}

impl TextObjectSearch {
    fn is_forward(self) -> bool {
        match self {
            Self::At(_) => true,
            Self::Extend(selection) => selection.is_forward_selection(),
        }
    }

    fn origin(self) -> Utf16Offset {
        match self {
            Self::At(position) => position,
            Self::Extend(selection) => selection.cursor(),
        }
    }
}

pub(crate) fn chars_under_cursor_range(
    text: &[u16],
    origin: Utf16Offset,
    count: usize,
) -> Result<MotionRange, WordMotionError> {
    if count == 0 {
        return Err(WordMotionError::InvalidCount);
    }

    for decoded in char::decode_utf16(text.iter().copied()) {
        decoded.map_err(|_| WordMotionError::InvalidUtf16)?;
    }

    let origin_index = usize::try_from(origin.0)
        .map_err(|_| WordMotionError::InvalidOrigin)?;
    if !GraphemeClusterSegmenter::new()
        .segment_utf16(text)
        .any(|offset| offset == origin_index)
    {
        return Err(WordMotionError::InvalidOrigin);
    }

    let line_range = logical_line_range(text, origin_index);
    let slice = &text[origin_index..line_range.end];

    let mut boundaries = GraphemeClusterSegmenter::new().segment_utf16(slice);
    let offset = boundaries.nth(count).unwrap_or(slice.len());

    let end = origin_index + offset;

    Ok(MotionRange {
        origin,
        destination: Utf16Offset(end as u64),
        kind: MotionRangeKind::char_exclusive(),
    })
}

pub(super) fn characterwise_range(
    text: &[u16],
    origin: Utf16Offset,
    destination: Utf16Offset,
    endpoint: MotionEndpoint,
) -> Range<usize> {
    // origin and destination can be either something like (0, 4) or (4, 0)
    // depending on direction, so we have to figure out which is the lower
    // or upper value
    let lower = origin.min(destination).as_usize();
    let upper = origin.max(destination).as_usize();

    let end = match endpoint {
        MotionEndpoint::Exclusive => upper,
        MotionEndpoint::Inclusive => {
            let tail = &text[upper..];
            let width = GraphemeClusterSegmenter::new()
                .segment_utf16(tail)
                .nth(1) // grab the next boundary after `upper` position
                .unwrap_or(0); // 0 if we're at EOF

            upper + width
        }
    };

    lower..end
}

#[cfg(test)]
mod tests {
    use super::*;

    use MotionEndpoint::{Exclusive, Inclusive};

    pub(super) fn motion_range(
        origin: u64,
        destination: u64,
        endpoint: MotionEndpoint,
    ) -> MotionRange {
        MotionRange {
            origin: Utf16Offset(origin),
            destination: Utf16Offset(destination),
            kind: MotionRangeKind::Characterwise(endpoint),
        }
    }

    pub(super) fn build_line_motion_range(
        origin: u64,
        destination: u64,
    ) -> MotionRange {
        MotionRange {
            origin: Utf16Offset(origin),
            destination: Utf16Offset(destination),
            kind: MotionRangeKind::Linewise,
        }
    }

    mod register_range {
        use super::*;

        #[test]
        fn exclusive_ranges_omit_the_later_endpoint_in_both_directions() {
            let text: Vec<_> = "one two".encode_utf16().collect();

            for (from, to) in [(0, 4), (4, 0)] {
                let range = motion_range(from, to, Exclusive);

                assert_eq!(range.register_range(&text), 0..4);
            }
        }

        #[test]
        fn inclusive_ranges_capture_the_entire_last_grapheme() {
            let text: Vec<_> = "xa👩‍💻z".encode_utf16().collect();

            for (from, to) in [(1, 2), (2, 1)] {
                let range = motion_range(from, to, Inclusive);

                assert_eq!(range.register_range(&text), 1..7);
            }
        }

        #[test]
        fn equal_endpoints_can_capture_one_grapheme_or_nothing() {
            let text: Vec<_> = "ae\u{301}z".encode_utf16().collect();
            let inclusive = motion_range(1, 1, Inclusive);
            let exclusive = motion_range(1, 1, Exclusive);

            assert_eq!(inclusive.register_range(&text), 1..3);
            assert_eq!(exclusive.register_range(&text), 1..1);
        }

        #[test]
        fn linewise_ranges_keep_indentation_and_only_internal_line_breaks() {
            for (input, start, end, expected) in [
                ("one\ntwo", 5, 5, 4..7),
                ("a\n  one\r\ntwo\r\nz", 5, 10, 2..12),
                ("one\rtwo\rthree", 5, 5, 4..7),
                ("one\n\nthree", 4, 4, 4..4),
                ("one\r\n", 5, 5, 5..5),
            ] {
                let text: Vec<_> = input.encode_utf16().collect();

                for (from, to) in [(start, end), (end, start)] {
                    let range = build_line_motion_range(from, to);

                    assert_eq!(
                        range.register_range(&text),
                        expected,
                        "{input:?} from {from} to {to}"
                    );
                }
            }
        }
    }

    mod normalize_for_operator {
        use super::*;

        #[test]
        fn promotes_both_directions_when_only_indentation_precedes_the_range() {
            for (input, start, end, previous_end) in [
                ("one\ntwo", 0, 4, 3),
                (" \tone\r\ntwo", 2, 7, 5),
                ("  one\rtwo", 1, 6, 5),
                ("one\n\ntwo", 0, 5, 4),
            ] {
                let text: Vec<u16> = input.encode_utf16().collect();

                for (from, to) in [(start, end), (end, start)] {
                    let range = motion_range(from, to, Exclusive);

                    let result = range.normalize_for_operator(&text);

                    assert_eq!(
                        result,
                        build_line_motion_range(start, previous_end),
                        "{input:?} from {from} to {to}"
                    );
                }
            }
        }

        #[test]
        fn preserves_the_line_break_after_a_partial_line() {
            for ending in ["\n", "\r", "\r\n"] {
                let input = format!("x 😀{ending}two");
                let text: Vec<u16> = input.encode_utf16().collect();
                let end = 4 + ending.len() as u64;

                for (from, to) in [(2, end), (end, 2)] {
                    let range = motion_range(from, to, Exclusive);

                    let result = range.normalize_for_operator(&text);

                    assert_eq!(result, motion_range(2, 4, Exclusive));
                }
            }
        }

        #[test]
        fn leaves_other_ranges_unchanged() {
            let text: Vec<u16> = "one\ntwo".encode_utf16().collect();

            for make_range in [
                || motion_range(0, 4, Inclusive),
                || build_line_motion_range(0, 4),
                || motion_range(0, 5, Exclusive),
                || motion_range(4, 4, Exclusive),
                || motion_range(6, 4, Exclusive),
            ] {
                let range = make_range().normalize_for_operator(&text);

                assert_eq!(range, make_range());
            }
        }
    }

    mod chars_under_cursor_range {
        use super::*;

        fn assert_range(input: &str, origin: u64, count: usize, end: u64) {
            let text: Vec<u16> = input.encode_utf16().collect();

            let result =
                chars_under_cursor_range(&text, Utf16Offset(origin), count);

            assert_eq!(
                result,
                Ok(motion_range(origin, end, Exclusive)),
                "{input:?} at offset {origin}, count {count}"
            );
        }

        #[test]
        fn counts_from_the_cursor_across_word_boundaries() {
            assert_range("abc", 1, 1, 2);
            assert_range("a! bc", 1, 3, 4);
        }

        #[test]
        fn clamps_to_the_remaining_characters_on_the_line() {
            for ending in ["\n", "\r", "\r\n"] {
                let text = format!("old{ending}abc{ending}next");
                let origin = 4 + ending.len() as u64;

                assert_range(&text, origin, 2, origin + 2);
                assert_range(&text, origin, usize::MAX, origin + 2);
            }

            assert_range("abc", 2, usize::MAX, 3);
        }

        #[test]
        fn counts_graphemes_and_returns_utf16_offsets() {
            let text = "a👩‍💻e\u{301}z";

            assert_range(text, 1, 1, 6);
            assert_range(text, 1, 2, 8);
            assert_range(text, 6, 1, 8);
        }

        #[test]
        fn returns_an_empty_range_when_no_characters_remain() {
            assert_range("", 0, 1, 0);
            assert_range("a\n\nb", 2, 3, 2);
            assert_range("a\r\nb", 1, 1, 1);
            assert_range("a\n", 2, 1, 2);
            assert_range("abc", 3, 1, 3);
        }

        #[test]
        fn rejects_zero_count_and_invalid_utf16() {
            let result = chars_under_cursor_range(&[0x61], Utf16Offset(0), 0);

            assert_eq!(result, Err(WordMotionError::InvalidCount));

            for text in [[0x61, 0xd800], [0xdc00, 0x61]] {
                let result = chars_under_cursor_range(&text, Utf16Offset(0), 1);

                assert_eq!(result, Err(WordMotionError::InvalidUtf16));
            }
        }

        #[test]
        fn rejects_origins_inside_a_grapheme_or_past_eof() {
            for (input, origin) in
                [("😀", 1), ("e\u{301}", 1), ("\r\n", 1), ("abc", 4)]
            {
                let text: Vec<u16> = input.encode_utf16().collect();

                let result =
                    chars_under_cursor_range(&text, Utf16Offset(origin), 1);

                assert_eq!(
                    result,
                    Err(WordMotionError::InvalidOrigin),
                    "{input:?}"
                );
            }
        }
    }
}
