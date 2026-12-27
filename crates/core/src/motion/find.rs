//! Pure character-find planning in UTF-16 coordinates.
//!
//! Targets are printable ASCII and must occur at a grapheme start.
//! TODO: Consider matching precomposed accents: `e` matches `e\u{0301}`,
//! but not `\u{00E9}`. Preserve original UTF-16 offsets if normalizing comparisons.

use super::{MotionRange, MotionRangeKind};
use crate::grapheme::{GraphemeCursor, GraphemeError, Utf16Offset};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FindDirection {
    Forward,
    Backward,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FindLanding {
    OnTarget,     // f motion
    BeforeTarget, // t motion
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum FindCharPositionError {
    InvalidUtf16,
    InvalidOrigin,
    UnsupportedTarget,
    InvalidOccurrence,
}

impl From<GraphemeError> for FindCharPositionError {
    fn from(error: GraphemeError) -> Self {
        match error {
            GraphemeError::InvalidUtf16 => Self::InvalidUtf16,
            GraphemeError::InvalidOrigin => Self::InvalidOrigin,
        }
    }
}

/// Finds a matching character on the current logical line.
///
/// Searches strictly before or after `origin`.
/// Returns `Ok(None)` when there aren't enough matches.
/// CR, LF and CRLF delimit logical lines. The end of the text is a valid origin.
///
/// # Arguments
///
/// * `text` — Document text encoded as UTF-16.
/// * `origin` — Position to search from, in UTF-16 code units.
/// * `target` — Printable ASCII character to find.
/// * `direction` — Search forward or backward from the origin.
/// * `landing` — Stop on the match or one grapheme short of it.
/// * `occurrence` — Which match to return: 1 means the nearest.
///
/// # Errors
///
/// Returns an error for malformed UTF-16, an invalid origin,
/// an unsupported target, or an occurrence of zero.
pub(crate) fn find_char_position(
    text: &[u16],
    origin: Utf16Offset,
    target: char,
    direction: FindDirection,
    landing: FindLanding,
    occurrence: usize,
) -> Result<Option<MotionRange>, FindCharPositionError> {
    if occurrence == 0 {
        return Err(FindCharPositionError::InvalidOccurrence);
    }

    if !target.is_ascii() || target.is_ascii_control() {
        return Err(FindCharPositionError::UnsupportedTarget);
    }

    let mut cursor = GraphemeCursor::at(text, origin)?.current_line_only();
    let mut remaining = occurrence;

    let destination = loop {
        let previous = cursor.position();
        let moved = match direction {
            FindDirection::Forward => cursor.advance(),
            FindDirection::Backward => cursor.retreat(),
        };

        if !moved {
            return Ok(None);
        }

        let Some(grapheme) = cursor.current() else {
            return Ok(None);
        };

        if grapheme.first_char() != target {
            continue;
        }

        remaining -= 1;
        if remaining == 0 {
            break match landing {
                FindLanding::OnTarget => grapheme.offset(),
                FindLanding::BeforeTarget => previous,
            };
        }
    };

    Ok(Some(MotionRange {
        origin,
        destination,
        kind: match direction {
            FindDirection::Forward => MotionRangeKind::char_inclusive(),
            FindDirection::Backward => MotionRangeKind::char_exclusive(),
        },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motion::MotionEndpoint::{Exclusive, Inclusive};
    use crate::motion::tests::motion_range;

    mod find_char_position {
        use super::*;

        mod till {
            use super::*;
            use FindDirection::{Backward, Forward};

            fn check(
                input: &str,
                origin: u64,
                target: char,
                direction: FindDirection,
                count: usize,
                expected: Option<MotionRange>,
            ) {
                let text: Vec<u16> = input.encode_utf16().collect();

                let result = find_char_position(
                    &text,
                    Utf16Offset(origin),
                    target,
                    direction,
                    FindLanding::BeforeTarget,
                    count,
                );

                assert_eq!(result, Ok(expected), "{direction:?} on {input:?}");
            }

            #[test]
            fn forward_stops_on_the_whole_grapheme_before_the_match() {
                // The emoji starts at offset 4 on the second logical line.
                check(
                    "x\r\na👩‍💻,",
                    3,
                    ',',
                    Forward,
                    1,
                    Some(motion_range(3, 4, Inclusive)),
                );
            }

            #[test]
            fn backward_skips_the_entire_matched_grapheme() {
                // The ASCII target matches the base of the accented e.
                check(
                    "x\r\ne\u{301}ab",
                    6,
                    'e',
                    Backward,
                    1,
                    Some(motion_range(6, 5, Exclusive)),
                );
            }

            #[test]
            fn forward_adjacent_target_returns_an_inclusive_stationary_range() {
                check(
                    "a,",
                    0,
                    ',',
                    Forward,
                    1,
                    Some(motion_range(0, 0, Inclusive)),
                );
            }

            #[test]
            fn backward_from_line_end_can_land_on_the_same_boundary() {
                check(
                    "ae\u{301}\r\nx",
                    3,
                    'e',
                    Backward,
                    1,
                    Some(motion_range(3, 3, Exclusive)),
                );
            }

            #[test]
            fn backward_adjacent_target_returns_an_exclusive_stationary_range()
            {
                check(
                    ",a",
                    1,
                    ',',
                    Backward,
                    1,
                    Some(motion_range(1, 1, Exclusive)),
                );
            }

            #[test]
            fn forward_count_skips_the_target_under_the_cursor() {
                check(
                    ",a,b,",
                    0,
                    ',',
                    Forward,
                    2,
                    Some(motion_range(0, 3, Inclusive)),
                );
            }

            #[test]
            fn backward_count_skips_the_target_under_the_cursor() {
                check(
                    ",a,b,",
                    4,
                    ',',
                    Backward,
                    2,
                    Some(motion_range(4, 1, Exclusive)),
                );
            }

            #[test]
            fn insufficient_matches_on_the_line_return_none() {
                for ending in ["\n", "\r", "\r\n"] {
                    let input = format!(",a{ending}b,");
                    let last = input.len() as u64 - 1;

                    check(&input, 1, ',', Forward, 1, None);
                    check(&input, last - 1, ',', Backward, 1, None);
                    check(&input, last, 'b', Backward, 2, None);
                }
            }
        }

        #[test]
        fn backward_find_requires_enough_matches() {
            let text: Vec<u16> = "e e x".encode_utf16().collect();

            let result = find_char_position(
                &text,
                Utf16Offset(4),
                'e',
                FindDirection::Backward,
                FindLanding::OnTarget,
                3,
            );

            assert_eq!(result, Ok(None));
        }

        #[test]
        fn backward_find_returns_requested_occurrence() {
            let text: Vec<u16> = "e e e x".encode_utf16().collect();

            let result = find_char_position(
                &text,
                Utf16Offset(6),
                'e',
                FindDirection::Backward,
                FindLanding::OnTarget,
                3,
            );

            assert_eq!(result, Ok(Some(motion_range(6, 0, Exclusive))));
        }

        #[test]
        fn forward_find_excludes_origin() {
            let text: Vec<u16> = "e e e".encode_utf16().collect();

            let result = find_char_position(
                &text,
                Utf16Offset(0),
                'e',
                FindDirection::Forward,
                FindLanding::OnTarget,
                2,
            );

            assert_eq!(result, Ok(Some(motion_range(0, 4, Inclusive))));
        }

        #[test]
        fn forward_find_stays_on_current_line() {
            let text: Vec<u16> = "x\ne".encode_utf16().collect();

            let result = find_char_position(
                &text,
                Utf16Offset(0),
                'e',
                FindDirection::Forward,
                FindLanding::OnTarget,
                1,
            );

            assert_eq!(result, Ok(None));
        }

        #[test]
        fn forward_find_returns_utf16_offset_after_emoji() {
            let text: Vec<u16> = "x😀e".encode_utf16().collect();

            let result = find_char_position(
                &text,
                Utf16Offset(0),
                'e',
                FindDirection::Forward,
                FindLanding::OnTarget,
                1,
            );

            assert_eq!(result, Ok(Some(motion_range(0, 3, Inclusive))));
        }

        #[test]
        fn forward_find_matches_base_of_combining_sequence() {
            // U+0301 is a combining acute accent: e + ◌́ forms the grapheme é.
            let text: Vec<u16> = "x e\u{0301}".encode_utf16().collect();

            let result = find_char_position(
                &text,
                Utf16Offset(0),
                'e',
                FindDirection::Forward,
                FindLanding::OnTarget,
                1,
            );

            assert_eq!(result, Ok(Some(motion_range(0, 2, Inclusive))));
        }

        #[test]
        fn forward_find_does_not_match_precomposed_accent() {
            // U+00E9 is é as one scalar, rather than e + a combining accent.
            // TODO: Consider accent-insensitive matching in the future.
            let text: Vec<u16> = "x \u{00E9}".encode_utf16().collect();

            let result = find_char_position(
                &text,
                Utf16Offset(0),
                'e',
                FindDirection::Forward,
                FindLanding::OnTarget,
                1,
            );

            assert_eq!(result, Ok(None));
        }

        #[test]
        fn rejects_origin_inside_combining_sequence() {
            // e is at offset 0; its combining acute accent is at offset 1.
            let text: Vec<u16> = "e\u{0301} x".encode_utf16().collect();

            let result = find_char_position(
                &text,
                Utf16Offset(1),
                'x',
                FindDirection::Forward,
                FindLanding::OnTarget,
                1,
            );

            assert_eq!(result, Err(FindCharPositionError::InvalidOrigin));
        }

        #[test]
        fn forward_find_on_empty_crlf_line_returns_none() {
            let text: Vec<u16> = "x\r\n\r\ne".encode_utf16().collect();

            let result = find_char_position(
                &text,
                Utf16Offset(3),
                'e',
                FindDirection::Forward,
                FindLanding::OnTarget,
                1,
            );

            assert_eq!(result, Ok(None));
        }

        #[test]
        fn backward_find_excludes_origin() {
            let text: Vec<u16> = "e e e".encode_utf16().collect();
            assert_eq!(
                find_char_position(
                    &text,
                    Utf16Offset(4),
                    'e',
                    FindDirection::Backward,
                    FindLanding::OnTarget,
                    2
                ),
                Ok(Some(motion_range(4, 0, Exclusive)))
            );
        }

        #[test]
        fn missing_or_insufficient_matches_return_none() {
            let text: Vec<u16> = "e x e".encode_utf16().collect();
            for direction in [FindDirection::Forward, FindDirection::Backward] {
                for (target, occurrence) in
                    [('z', 1), ('e', 2), ('e', usize::MAX)]
                {
                    assert_eq!(
                        find_char_position(
                            &text,
                            Utf16Offset(2),
                            target,
                            direction,
                            FindLanding::OnTarget,
                            occurrence
                        ),
                        Ok(None),
                        "{direction:?}, {target:?}, {occurrence}"
                    );
                }
            }
        }

        #[test]
        fn searches_stay_between_lf_cr_and_crlf_endings() {
            for ending in ["\n", "\r", "\r\n"] {
                let text: Vec<u16> =
                    format!("e{ending}x{ending}e").encode_utf16().collect();
                let origin = Utf16Offset(1 + ending.len() as u64);
                for direction in
                    [FindDirection::Forward, FindDirection::Backward]
                {
                    assert_eq!(
                        find_char_position(
                            &text,
                            origin,
                            'e',
                            direction,
                            FindLanding::OnTarget,
                            1
                        ),
                        Ok(None),
                        "{ending:?}, {direction:?}"
                    );
                }
            }
        }

        #[test]
        fn returns_document_offsets_on_later_lines() {
            let text: Vec<u16> = "😀\r\ne x e".encode_utf16().collect();
            for (direction, expected, endpoint) in [
                (FindDirection::Forward, 8, Inclusive),
                (FindDirection::Backward, 4, Exclusive),
            ] {
                assert_eq!(
                    find_char_position(
                        &text,
                        Utf16Offset(6),
                        'e',
                        direction,
                        FindLanding::OnTarget,
                        1
                    ),
                    Ok(Some(motion_range(6, expected, endpoint)))
                );
            }
        }

        #[test]
        fn empty_text_and_empty_lines_have_no_matches() {
            for (input, origin) in
                [("", 0), ("\n", 0), ("\n", 1), ("e\n\ne", 2), ("e\r\n", 3)]
            {
                let text: Vec<u16> = input.encode_utf16().collect();
                for direction in
                    [FindDirection::Forward, FindDirection::Backward]
                {
                    assert_eq!(
                        find_char_position(
                            &text,
                            Utf16Offset(origin),
                            'e',
                            direction,
                            FindLanding::OnTarget,
                            1
                        ),
                        Ok(None),
                        "{input:?}, {origin}, {direction:?}"
                    );
                }
            }
        }

        #[test]
        fn accepts_origin_at_text_end() {
            let text: Vec<u16> = "e😀".encode_utf16().collect();
            assert_eq!(
                find_char_position(
                    &text,
                    Utf16Offset(3),
                    'e',
                    FindDirection::Backward,
                    FindLanding::OnTarget,
                    1
                ),
                Ok(Some(motion_range(3, 0, Exclusive)))
            );
            assert_eq!(
                find_char_position(
                    &text,
                    Utf16Offset(3),
                    'e',
                    FindDirection::Forward,
                    FindLanding::OnTarget,
                    1
                ),
                Ok(None)
            );
        }

        #[test]
        fn backward_find_matches_combining_base_after_emoji() {
            // U+0301 attaches to e; the preceding emoji occupies two UTF-16 units.
            let text: Vec<u16> = "😀e\u{0301} x".encode_utf16().collect();
            assert_eq!(
                find_char_position(
                    &text,
                    Utf16Offset(5),
                    'e',
                    FindDirection::Backward,
                    FindLanding::OnTarget,
                    1
                ),
                Ok(Some(motion_range(5, 2, Exclusive)))
            );
        }

        #[test]
        fn skips_ascii_target_inside_a_grapheme() {
            // U+0600 has the Unicode Prepend property: it joins the following e.
            // That e is ASCII, but is not a valid grapheme start.
            let text: Vec<u16> = "x \u{0600}e e x".encode_utf16().collect();
            for (origin, direction, endpoint) in [
                (0, FindDirection::Forward, Inclusive),
                (7, FindDirection::Backward, Exclusive),
            ] {
                assert_eq!(
                    find_char_position(
                        &text,
                        Utf16Offset(origin),
                        'e',
                        direction,
                        FindLanding::OnTarget,
                        1
                    ),
                    Ok(Some(motion_range(origin, 5, endpoint)))
                );
                assert_eq!(
                    find_char_position(
                        &text,
                        Utf16Offset(origin),
                        'e',
                        direction,
                        FindLanding::OnTarget,
                        2
                    ),
                    Ok(None)
                );
            }
        }

        #[test]
        fn rejects_origin_inside_surrogate_pair_emoji_sequence_or_crlf() {
            for (input, origin) in [
                ("😀x", 1),
                ("👩\u{200D}💻x", 2),
                ("👩\u{200D}💻x", 3),
                ("x\r\ne", 2),
            ] {
                let text: Vec<u16> = input.encode_utf16().collect();
                assert_eq!(
                    find_char_position(
                        &text,
                        Utf16Offset(origin),
                        'x',
                        FindDirection::Forward,
                        FindLanding::OnTarget,
                        1
                    ),
                    Err(FindCharPositionError::InvalidOrigin),
                    "{input:?}, {origin}"
                );
            }
        }

        #[test]
        fn rejects_out_of_bounds_origin() {
            for origin in [2, u64::MAX] {
                assert_eq!(
                    find_char_position(
                        &[u16::from(b'x')],
                        Utf16Offset(origin),
                        'x',
                        FindDirection::Forward,
                        FindLanding::OnTarget,
                        1
                    ),
                    Err(FindCharPositionError::InvalidOrigin)
                );
            }
        }

        #[test]
        fn rejects_malformed_utf16_even_outside_current_line() {
            for text in [
                vec![0xD800],
                vec![0xDC00],
                vec![0xD800, 0x0065],
                vec![0x0078, 0x000A, 0xD800],
            ] {
                assert_eq!(
                    find_char_position(
                        &text,
                        Utf16Offset(0),
                        'e',
                        FindDirection::Forward,
                        FindLanding::OnTarget,
                        1
                    ),
                    Err(FindCharPositionError::InvalidUtf16)
                );
            }
        }

        #[test]
        fn rejects_zero_occurrence() {
            assert_eq!(
                find_char_position(
                    &[],
                    Utf16Offset(0),
                    'e',
                    FindDirection::Forward,
                    FindLanding::OnTarget,
                    0
                ),
                Err(FindCharPositionError::InvalidOccurrence)
            );
        }

        #[test]
        fn rejects_non_ascii_and_control_targets() {
            for target in
                ['é', '😀', '\u{0301}', '\0', '\t', '\n', '\r', '\u{007F}']
            {
                assert_eq!(
                    find_char_position(
                        &[],
                        Utf16Offset(0),
                        target,
                        FindDirection::Forward,
                        FindLanding::OnTarget,
                        1
                    ),
                    Err(FindCharPositionError::UnsupportedTarget),
                    "{target:?}"
                );
            }
        }

        #[test]
        fn accepts_space_and_punctuation_targets() {
            let text: Vec<u16> = "x ~".encode_utf16().collect();
            for (target, expected) in [(' ', 1), ('~', 2)] {
                assert_eq!(
                    find_char_position(
                        &text,
                        Utf16Offset(0),
                        target,
                        FindDirection::Forward,
                        FindLanding::OnTarget,
                        1
                    ),
                    Ok(Some(motion_range(0, expected, Inclusive)))
                );
            }
        }
    }
}
