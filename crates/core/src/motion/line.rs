//! Cursor positioning and motions within and between logical lines.

use icu_segmenter::GraphemeClusterSegmenter;

use super::{
    CRLF, CursorPolicy, LineMotionError, MotionRange, MotionRangeKind,
};
use crate::grapheme::{GraphemeCursor, Utf16Offset, logical_line_range};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PreferredColumn {
    /// A specific column offset
    Column(usize),

    /// Whatever the EOL column is, computed for the line in question
    EndOfLine,
}

impl PreferredColumn {
    /// Find the UTF-16 offset for a zero-based grapheme column.
    ///
    /// On short lines, `cursor_policy` determines whether the cursor
    /// clamps to the last grapheme or the boundary immediately after it.
    ///
    /// | Line     | Column | `OnCharacter` | `AllowPastEnd` |
    /// |----------|--------|---------------|----------------|
    /// | `"abc"`  | 1      | 1             | 1              |
    /// | `"abc"`  | 3      | 2             | 3              |
    /// | `"abc"`  | 9      | 2             | 3              |
    /// | `"😀ab"` | 1      | 2             | 2              |
    /// | `"😀ab"` | 9      | 3             | 4              |
    /// | `""`     | 9      | 0             | 0              |
    pub(super) fn offset(&self, line: &[u16], policy: CursorPolicy) -> usize {
        let mut last_start = 0;

        for (index, start) in GraphemeClusterSegmenter::new()
            .segment_utf16(line)
            .enumerate()
        {
            if start == line.len() && policy == CursorPolicy::OnCharacter {
                // The segmenter also yields the boundary past the last grapheme
                break;
            }

            if *self == Self::Column(index) {
                return start;
            }

            last_start = start;
        }

        last_start
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineMotion {
    Left,  // h
    Right, // l
    Start, // 0
    End,   // $
    Up,    // k
    Down,  // j
}

pub(crate) fn caret_grapheme_column(
    text: &[u16],
    origin: Utf16Offset,
) -> Result<usize, LineMotionError> {
    // Ensure the origin is on a grapheme boundary
    let origin_index = usize::try_from(origin.0)
        .map_err(|_| LineMotionError::InvalidOrigin)?;

    if origin_index > text.len() {
        return Err(LineMotionError::InvalidOrigin);
    }

    if origin_index > 0 && text[origin_index - 1..].starts_with(&CRLF) {
        return Err(LineMotionError::InvalidOrigin);
    }

    let line = logical_line_range(text, origin_index);
    let segmenter = GraphemeClusterSegmenter::new();

    // Search our way to the same column offset on the line we've
    // searched up to:
    let column = segmenter
        .segment_utf16(&text[line.clone()])
        .position(|offset| offset == origin_index - line.start)
        .ok_or(LineMotionError::InvalidOrigin)?;

    Ok(column)
}

fn last_grapheme_start(text: &[u16]) -> usize {
    GraphemeClusterSegmenter::new()
        .segment_utf16(text)
        .take_while(|&offset| offset < text.len())
        .last()
        .unwrap_or(0)
}

pub(crate) fn normal_cursor_position(
    text: &[u16],
    cursor: Utf16Offset,
) -> Utf16Offset {
    let index = cursor.as_usize();
    let line = logical_line_range(text, index);

    if index == line.end {
        let position = line.start + last_grapheme_start(&text[line]);
        Utf16Offset(position as u64)
    } else {
        cursor
    }
}

pub(crate) fn line_motion_range(
    text: &[u16],
    origin: Utf16Offset,
    motion: LineMotion,
    count: usize,
    preferred_column: Option<PreferredColumn>,
    cursor_policy: CursorPolicy,
) -> Result<Option<MotionRange>, LineMotionError> {
    if count == 0 {
        return Err(LineMotionError::InvalidCount);
    }

    let mut cursor = GraphemeCursor::at(text, origin)?;

    match motion {
        LineMotion::Left => {
            cursor = cursor.current_line_only();

            for _ in 0..count {
                if !cursor.retreat() {
                    break;
                }
            }

            Ok(Some(MotionRange {
                origin,
                destination: cursor.position(),
                kind: MotionRangeKind::char_exclusive(),
            }))
        }
        LineMotion::Right => {
            cursor = cursor.current_line_only();

            for _ in 0..count {
                if !cursor.advance() {
                    break;
                }

                if cursor_policy == CursorPolicy::OnCharacter
                    && cursor.current().is_none()
                {
                    cursor.retreat();
                    break;
                }
            }

            Ok(Some(MotionRange {
                origin,
                destination: cursor.position(),
                kind: MotionRangeKind::char_exclusive(),
            }))
        }
        LineMotion::Start => {
            cursor = cursor.current_line_only();
            cursor.move_to_line_start();

            Ok(Some(MotionRange {
                origin,
                destination: cursor.position(),
                kind: MotionRangeKind::char_exclusive(),
            }))
        }
        LineMotion::End => {
            if count > 1 && !cursor.move_down(count - 1) {
                return Ok(Some(MotionRange {
                    origin,
                    destination: origin,
                    kind: MotionRangeKind::char_exclusive(),
                }));
            }

            cursor = cursor.current_line_only();
            cursor.move_to_line_end();

            if cursor_policy == CursorPolicy::OnCharacter {
                cursor.retreat();
            }

            let kind =
                if cursor.is_on_empty_line() && cursor.position() == origin {
                    MotionRangeKind::char_exclusive()
                } else {
                    MotionRangeKind::char_inclusive()
                };

            Ok(Some(MotionRange {
                origin,
                destination: cursor.position(),
                kind,
            }))
        }
        LineMotion::Up | LineMotion::Down => {
            let column = preferred_column
                .unwrap_or(PreferredColumn::Column(cursor.column()));

            let moved = if motion == LineMotion::Up {
                cursor.move_up(count)
            } else {
                cursor.move_down(count)
            };

            if !moved {
                return Ok(None);
            }

            cursor = cursor.current_line_only();

            match column {
                PreferredColumn::Column(column) => {
                    cursor.move_to_column(column)
                }
                PreferredColumn::EndOfLine => cursor.move_to_line_end(),
            }

            if cursor_policy == CursorPolicy::OnCharacter
                && cursor.current().is_none()
            {
                cursor.retreat();
            }

            Ok(Some(MotionRange {
                origin,
                destination: cursor.position(),
                kind: MotionRangeKind::Linewise,
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motion::MotionEndpoint::{Exclusive, Inclusive};
    use crate::motion::tests::{build_line_motion_range, motion_range};

    #[test]
    fn caret_grapheme_column_counts_from_the_start_of_the_logical_line() {
        for (input, offset, column) in [
            ("", 0, 0),
            ("abc", 0, 0),
            ("abc", 2, 2),
            ("abc", 3, 3),
            ("a\tb", 2, 2),
            ("😀x", 2, 1),
            ("e\u{301}x", 2, 1),
            ("👩‍💻x", 5, 1),
            ("abc\nx", 4, 0),
            ("ab\rxy", 4, 1),
            ("ab\r\nxy", 2, 2),
            ("ab\r\nxy", 5, 1),
            ("a\n\nb", 2, 0),
            ("a\n", 2, 0),
        ] {
            let text: Vec<u16> = input.encode_utf16().collect();

            let result = caret_grapheme_column(&text, Utf16Offset(offset));

            assert_eq!(result, Ok(column), "{input:?} at offset {offset}");
        }
    }

    #[test]
    fn caret_grapheme_column_rejects_invalid_origins() {
        for (input, offset) in [
            ("abc", 4),
            ("😀x", 1),
            ("e\u{301}x", 1),
            ("👩‍💻x", 2),
            ("ab\r\nxy", 3),
        ] {
            let text: Vec<u16> = input.encode_utf16().collect();

            let result = caret_grapheme_column(&text, Utf16Offset(offset));

            assert_eq!(
                result,
                Err(LineMotionError::InvalidOrigin),
                "{input:?} at offset {offset}"
            );
        }
    }

    mod logical_line_range {
        use super::*;

        #[test]
        fn excludes_line_endings_at_valid_origins() {
            for (input, origin, expected) in [
                ("", 0, 0..0),
                ("ab", 0, 0..2),
                ("ab", 2, 0..2),
                ("ab\ncd", 2, 0..2),
                ("ab\ncd", 3, 3..5),
                ("ab\rcd", 3, 3..5),
                ("ab\r\ncd", 2, 0..2),
                ("ab\r\ncd", 4, 4..6),
                ("ab\r\ncd", 6, 4..6),
                ("\r\n\r\n", 2, 2..2),
                ("ab\r\n", 4, 4..4),
            ] {
                let text: Vec<u16> = input.encode_utf16().collect();
                assert_eq!(
                    logical_line_range(&text, origin),
                    expected,
                    "{input:?}, {origin}"
                );
            }
        }
    }

    mod line_motion_range {
        use super::*;

        #[test]
        fn end_lands_on_the_final_grapheme_of_the_current_line() {
            let text: Vec<u16> = "a👩‍💻\ntwo".encode_utf16().collect();

            let result = line_motion_range(
                &text,
                Utf16Offset(0),
                LineMotion::End,
                1,
                None,
                CursorPolicy::OnCharacter,
            );

            assert_eq!(result, Ok(Some(motion_range(0, 1, Inclusive))));
        }

        #[test]
        fn end_on_an_empty_line_excludes_the_line_break() {
            for (input, origin) in
                [("\nxyz", 0), ("abc\n\nxyz", 4), ("abc\r\n\r\nxyz", 5)]
            {
                let text: Vec<_> = input.encode_utf16().collect();

                let result = line_motion_range(
                    &text,
                    Utf16Offset(origin),
                    LineMotion::End,
                    1,
                    None,
                    CursorPolicy::OnCharacter,
                );

                assert_eq!(
                    result,
                    Ok(Some(motion_range(origin, origin, Exclusive))),
                    "{input:?} at offset {origin}"
                );
            }
        }

        #[test]
        fn counted_end_never_retreats_across_an_empty_destination_line() {
            for (input, origin, count, destination) in [
                ("abc\n\nxyz", 0, 2, 4),
                ("abc\r\n\r\nxyz", 1, 2, 5),
                ("abc\r\n", 0, 2, 5),
            ] {
                let text: Vec<u16> = input.encode_utf16().collect();

                let result = line_motion_range(
                    &text,
                    Utf16Offset(origin),
                    LineMotion::End,
                    count,
                    None,
                    CursorPolicy::OnCharacter,
                );

                assert_eq!(
                    result,
                    Ok(Some(motion_range(origin, destination, Inclusive))),
                    "{count}$ on {input:?} at offset {origin}"
                );
            }
        }

        #[test]
        fn counted_end_includes_the_current_line_in_the_count() {
            let text: Vec<u16> = "one\r\ntwo\r\nthree".encode_utf16().collect();

            let result = line_motion_range(
                &text,
                Utf16Offset(1),
                LineMotion::End,
                2,
                None,
                CursorPolicy::OnCharacter,
            );

            assert_eq!(result, Ok(Some(motion_range(1, 7, Inclusive))));
        }

        #[test]
        fn counted_end_stops_on_the_last_available_line() {
            let text: Vec<u16> = "one\ntwo".encode_utf16().collect();

            let result = line_motion_range(
                &text,
                Utf16Offset(1),
                LineMotion::End,
                9,
                None,
                CursorPolicy::OnCharacter,
            );

            assert_eq!(result, Ok(Some(motion_range(1, 6, Inclusive))));
        }

        #[test]
        fn counted_end_keeps_the_caret_when_already_on_the_last_line() {
            let text: Vec<u16> = "one\ntwo".encode_utf16().collect();
            let origin = Utf16Offset(5);

            let result = line_motion_range(
                &text,
                origin,
                LineMotion::End,
                2,
                None,
                CursorPolicy::OnCharacter,
            );

            assert_eq!(result, Ok(Some(motion_range(5, 5, Exclusive))));
        }

        #[test]
        fn start_lands_before_the_current_lines_indentation() {
            let text: Vec<u16> = "one\n  two".encode_utf16().collect();

            let result = line_motion_range(
                &text,
                Utf16Offset(7),
                LineMotion::Start,
                1,
                None,
                CursorPolicy::OnCharacter,
            );

            assert_eq!(result, Ok(Some(motion_range(7, 4, Exclusive))));
        }

        #[test]
        fn left_moves_across_a_whole_emoji_grapheme() {
            let text: Vec<u16> = "a👩‍💻bc".encode_utf16().collect();

            let result = line_motion_range(
                &text,
                Utf16Offset(6),
                LineMotion::Left,
                1,
                None,
                CursorPolicy::OnCharacter,
            );

            assert_eq!(result, Ok(Some(motion_range(6, 1, Exclusive))));
        }

        #[test]
        fn right_moves_across_a_whole_emoji_grapheme() {
            let text: Vec<u16> = "a👩‍💻bc".encode_utf16().collect();

            let result = line_motion_range(
                &text,
                Utf16Offset(1),
                LineMotion::Right,
                1,
                None,
                CursorPolicy::OnCharacter,
            );

            assert_eq!(result, Ok(Some(motion_range(1, 6, Exclusive))));
        }

        #[test]
        fn counted_right_stops_at_the_last_grapheme_of_the_current_line() {
            let text: Vec<u16> = "one\ntwo".encode_utf16().collect();

            let result = line_motion_range(
                &text,
                Utf16Offset(1),
                LineMotion::Right,
                9,
                None,
                CursorPolicy::OnCharacter,
            );

            assert_eq!(result, Ok(Some(motion_range(1, 2, Exclusive))));
        }

        #[test]
        fn counted_left_stops_at_the_start_of_the_current_line() {
            let text: Vec<u16> = "one\ntwo".encode_utf16().collect();

            let result = line_motion_range(
                &text,
                Utf16Offset(5),
                LineMotion::Left,
                9,
                None,
                CursorPolicy::OnCharacter,
            );

            assert_eq!(result, Ok(Some(motion_range(5, 4, Exclusive))));
        }

        #[test]
        fn rejects_zero_count() {
            let text: Vec<u16> = "one".encode_utf16().collect();

            let result = line_motion_range(
                &text,
                Utf16Offset(0),
                LineMotion::Left,
                0,
                None,
                CursorPolicy::OnCharacter,
            );

            assert_eq!(result, Err(LineMotionError::InvalidCount));
        }

        #[test]
        fn rejects_malformed_utf16_on_a_later_line() {
            let text = [u16::from(b'a'), u16::from(b'\n'), 0xD800];

            let result = line_motion_range(
                &text,
                Utf16Offset(0),
                LineMotion::Left,
                1,
                None,
                CursorPolicy::OnCharacter,
            );

            assert_eq!(result, Err(LineMotionError::InvalidUtf16));
        }

        #[test]
        fn rejects_origin_past_text_end() {
            let text: Vec<u16> = "a".encode_utf16().collect();

            let result = line_motion_range(
                &text,
                Utf16Offset(2),
                LineMotion::Left,
                1,
                None,
                CursorPolicy::OnCharacter,
            );

            assert_eq!(result, Err(LineMotionError::InvalidOrigin));
        }

        #[test]
        fn rejects_origin_inside_a_grapheme() {
            for input in ["😀", "e\u{301}", "\r\n"] {
                let text: Vec<u16> = input.encode_utf16().collect();

                let result = line_motion_range(
                    &text,
                    Utf16Offset(1),
                    LineMotion::Left,
                    1,
                    None,
                    CursorPolicy::OnCharacter,
                );

                assert_eq!(
                    result,
                    Err(LineMotionError::InvalidOrigin),
                    "{input:?}"
                );
            }
        }

        #[test]
        fn k_on_the_first_line_has_no_target() {
            let text: Vec<u16> = "abc\ndef".encode_utf16().collect();

            let result = line_motion_range(
                &text,
                Utf16Offset(1),
                LineMotion::Up,
                1,
                None,
                CursorPolicy::OnCharacter,
            );

            assert_eq!(result, Ok(None));
        }

        #[test]
        fn basic_k_up_motion_works() {
            let text: Vec<u16> = "abc\ndef".encode_utf16().collect();
            let origin = Utf16Offset(5);

            let result = line_motion_range(
                &text,
                origin,
                LineMotion::Up,
                1,
                None,
                CursorPolicy::OnCharacter,
            );

            assert_eq!(result, Ok(Some(build_line_motion_range(5, 1))));
        }

        #[test]
        fn counted_k_keeps_the_original_column_across_a_short_line() {
            let text: Vec<u16> = "top\nABCD\nx\nabcd".encode_utf16().collect();
            let origin = Utf16Offset(14);

            let result = line_motion_range(
                &text,
                origin,
                LineMotion::Up,
                2,
                None,
                CursorPolicy::OnCharacter,
            );

            assert_eq!(result, Ok(Some(build_line_motion_range(14, 7))));
        }

        #[test]
        fn counted_k_stops_on_the_first_line_when_the_count_is_too_large() {
            let text: Vec<u16> = "abc\nd\ne\nf\nxyz".encode_utf16().collect();
            let origin = Utf16Offset(12);

            let result = line_motion_range(
                &text,
                origin,
                LineMotion::Up,
                10,
                None,
                CursorPolicy::OnCharacter,
            );

            assert_eq!(result, Ok(Some(build_line_motion_range(12, 2))));
        }

        #[test]
        fn j_moves_down_one_line() {
            let text: Vec<u16> = "abc\ndef".encode_utf16().collect();

            let result = line_motion_range(
                &text,
                Utf16Offset(1),
                LineMotion::Down,
                1,
                None,
                CursorPolicy::OnCharacter,
            );

            assert_eq!(result, Ok(Some(build_line_motion_range(1, 5))));
        }

        #[test]
        fn j_moves_to_the_same_grapheme_column_on_the_next_line() {
            let text: Vec<u16> = "abc\n😀ef".encode_utf16().collect();

            let result = line_motion_range(
                &text,
                Utf16Offset(1),
                LineMotion::Down,
                1,
                None,
                CursorPolicy::OnCharacter,
            );

            assert_eq!(result, Ok(Some(build_line_motion_range(1, 6))));
        }

        #[test]
        fn counted_j_keeps_the_original_column_across_a_short_line() {
            let text: Vec<u16> = "abcd\r\nx\r\nABCD".encode_utf16().collect();

            let result = line_motion_range(
                &text,
                Utf16Offset(3),
                LineMotion::Down,
                2,
                None,
                CursorPolicy::OnCharacter,
            );

            assert_eq!(result, Ok(Some(build_line_motion_range(3, 12))));
        }

        #[test]
        fn counted_j_stops_on_the_last_available_line() {
            let text: Vec<u16> = "abcd\nxy".encode_utf16().collect();

            let result = line_motion_range(
                &text,
                Utf16Offset(3),
                LineMotion::Down,
                10,
                None,
                CursorPolicy::OnCharacter,
            );

            assert_eq!(result, Ok(Some(build_line_motion_range(3, 6))));
        }

        #[test]
        fn j_can_reach_a_trailing_empty_line() {
            let text: Vec<u16> = "abc\n".encode_utf16().collect();

            let result = line_motion_range(
                &text,
                Utf16Offset(1),
                LineMotion::Down,
                1,
                None,
                CursorPolicy::OnCharacter,
            );

            assert_eq!(result, Ok(Some(build_line_motion_range(1, 4))));
        }

        #[test]
        fn j_on_the_last_line_has_no_target() {
            let text: Vec<u16> = "abc\ndef".encode_utf16().collect();

            let result = line_motion_range(
                &text,
                Utf16Offset(5),
                LineMotion::Down,
                1,
                None,
                CursorPolicy::OnCharacter,
            );

            assert_eq!(result, Ok(None));
        }
    }
}
