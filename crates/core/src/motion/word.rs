//! Word motions and the inner word text object.

use icu_properties::CodePointSetData;
use icu_properties::props::{ExtendedPictographic, RegionalIndicator};
use std::ops::RangeInclusive;

use super::{
    CursorPolicy, MotionRange, MotionRangeKind, TextObjectSearch,
    WordMotionError,
};
use crate::grapheme::{Grapheme, GraphemeCursor, Utf16Offset};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WordClass {
    Emoji,
    Ideograph,
    Keyword,
    LineBreak,
    Punctuation,
    Whitespace,
}

fn is_emoji_like(ch: char) -> bool {
    CodePointSetData::new::<ExtendedPictographic>().contains(ch)
        || CodePointSetData::new::<RegionalIndicator>().contains(ch)
}

const IDEOGRAPH_RANGES: &[RangeInclusive<u32>] = &[
    0x3300..=0x9fff,
    0xf900..=0xfaff,
    0x20000..=0x2a6df,
    0x2a700..=0x2b81f,
    0x2f800..=0x2fa1f,
];
fn is_ideograph(ch: char) -> bool {
    IDEOGRAPH_RANGES
        .iter()
        .any(|range| range.contains(&u32::from(ch)))
}

impl WordClass {
    fn of(ch: char) -> Self {
        // This is not exhaustive yet!
        match ch {
            ' ' | '\t' => Self::Whitespace,
            // Neovim classifies U+2000 through U+200B as whitespace
            '\u{2000}'..='\u{200b}' => Self::Whitespace,
            '\r' | '\n' => Self::LineBreak,
            '_' => Self::Keyword,
            '\u{c0}'..='\u{ff}' => Self::Keyword,
            c if c.is_ascii_alphanumeric() => Self::Keyword,
            c if c > '\u{ff}' && is_emoji_like(c) => Self::Emoji,
            c if is_ideograph(c) => Self::Ideograph,
            _ => Self::Punctuation,
        }
    }

    fn is_word(self) -> bool {
        !matches!(self, Self::Whitespace | Self::LineBreak)
    }

    fn starts_word_after(self, left: Self) -> bool {
        match self {
            Self::LineBreak => left == Self::LineBreak,
            Self::Whitespace => false,
            _ => self != left,
        }
    }
}

impl Grapheme<'_> {
    fn word_class(&self) -> WordClass {
        WordClass::of(self.first_char())
    }
}

impl GraphemeCursor<'_> {
    fn is_word_start(&self) -> bool {
        let Some(current) = self.current() else {
            return false;
        };

        let left = self
            .previous()
            .map(|g| g.word_class())
            .unwrap_or(WordClass::LineBreak);

        current.word_class().starts_word_after(left)
    }

    fn previous_is_word_end(&self) -> bool {
        let Some(previous) = self.previous() else {
            return false;
        };

        let class = previous.word_class();

        class.is_word()
            && self.current().is_none_or(|g| g.word_class() != class)
    }

    fn move_to_run_start(&mut self) {
        let Some(current) = self.current() else {
            return;
        };

        let class = current.word_class();

        if class == WordClass::LineBreak {
            return;
        }

        while self.previous().is_some_and(|g| g.word_class() == class) {
            self.retreat();
        }
    }

    fn move_past_run_end(&mut self) {
        let Some(current) = self.current() else {
            return;
        };

        let class = current.word_class();

        if class == WordClass::LineBreak {
            self.advance();
            return;
        }

        while self.current().is_some_and(|g| g.word_class() == class) {
            self.advance();
        }
    }

    fn move_past_next_inner_word(&mut self) -> bool {
        if self.is_at_eof() {
            return false;
        }

        if self.is_at_end_of_line() {
            // Skip at most one new line
            self.advance();
        }

        self.move_past_run_end();

        true
    }

    fn move_to_previous_inner_word_start(&mut self) -> bool {
        if !self.retreat() {
            return false;
        }

        // Cross the line break unless we landed on an empty line
        if self.is_at_end_of_line() && !self.is_on_empty_line() {
            self.retreat();
        }

        self.move_to_run_start();

        true
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum WordForwardSearch {
    Motion(CursorPolicy),
    Operator,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum WordEndSearch {
    AfterOrigin,     // for e, ce
    AtOrAfterOrigin, // for cw on a non-blank
}

/// For `iw`, the motion origin is the start of the text object and the
/// destination is its exclusive end. The input origin is the caret.
pub(crate) fn inner_word_range(
    text: &[u16],
    search: TextObjectSearch,
    count: usize,
) -> Result<Option<MotionRange>, WordMotionError> {
    if count == 0 {
        return Err(WordMotionError::InvalidCount);
    }

    let origin = search.origin();
    let forward = search.is_forward();

    let mut cursor = GraphemeCursor::at(text, origin)?;

    if cursor.is_at_eof() && !cursor.is_on_empty_line() {
        return Ok(None);
    }

    let (start, consumed) = match search {
        TextObjectSearch::At(_) => {
            cursor.move_to_run_start();
            let start = cursor.position();

            // select the first inner word, basically (and save off start)
            if !cursor.is_on_empty_line() {
                cursor.move_past_run_end();
            }

            (start, 1)
        }
        TextObjectSearch::Extend(_) => {
            if forward {
                // When extending, we need to move one grapheme ahead so we can
                // consume the next run.
                cursor.advance();
            }

            (origin, 0)
        }
    };

    for _ in consumed..count {
        let moved = if forward {
            cursor.move_past_next_inner_word()
        } else {
            cursor.move_to_previous_inner_word_start()
        };

        if !moved {
            return Ok(None);
        }
    }

    let (start, end) = if forward {
        (start, cursor.position())
    } else {
        (cursor.position(), start)
    };

    Ok(Some(MotionRange {
        origin: start,
        destination: end,
        kind: MotionRangeKind::char_exclusive(),
    }))
}

pub(crate) fn word_backward_position(
    text: &[u16],
    origin: Utf16Offset,
    count: usize,
) -> Result<MotionRange, WordMotionError> {
    if count == 0 {
        return Err(WordMotionError::InvalidCount);
    }

    let mut cursor = GraphemeCursor::at(text, origin)?;
    let mut remaining = count;

    while cursor.retreat() {
        if cursor.is_word_start() {
            remaining -= 1;

            if remaining == 0 {
                break;
            }
        }
    }

    Ok(MotionRange {
        origin,
        destination: cursor.position(),
        kind: MotionRangeKind::char_exclusive(),
    })
}

pub(crate) fn word_end_position(
    text: &[u16],
    origin: Utf16Offset,
    search: WordEndSearch,
    count: usize,
    cursor_policy: CursorPolicy,
) -> Result<MotionRange, WordMotionError> {
    if count == 0 {
        return Err(WordMotionError::InvalidCount);
    }

    let mut cursor = GraphemeCursor::at(text, origin)?;
    let mut remaining = count;

    if search == WordEndSearch::AfterOrigin {
        cursor.advance();
    }

    while cursor.advance() {
        if cursor.previous_is_word_end() {
            remaining -= 1;

            if remaining == 0 {
                break;
            }
        }
    }

    let stay_at_eof =
        remaining > 0 && cursor_policy == CursorPolicy::AllowPastEnd;

    if !stay_at_eof && cursor.position() != origin {
        cursor.retreat();
    }

    Ok(MotionRange {
        origin,
        destination: cursor.position(),
        kind: MotionRangeKind::char_inclusive(),
    })
}

pub(crate) fn word_forward_position(
    text: &[u16],
    origin: Utf16Offset,
    count: usize,
    search: WordForwardSearch,
) -> Result<MotionRange, WordMotionError> {
    if count == 0 {
        return Err(WordMotionError::InvalidCount);
    }

    let mut cursor = GraphemeCursor::at(text, origin)?;
    let mut remaining = count; // how many matches we have left to find

    // Search until the requested word or reach EOF
    while cursor.advance() {
        // When w is used with an operator, the final step stops at
        // the line boundary instead of continuing to the next word.
        //
        // Given "|one\ntwo three":
        //   w   → "one\n|two three"
        //   dw  → deletes "one"
        //   2dw → deletes "one\ntwo "
        //
        // Earlier steps may cross lines normally. Check both boundaries
        // because advancing from an empty line lands at the beginning
        // of the next line.
        if search == WordForwardSearch::Operator
            && remaining == 1
            && (cursor.is_at_beginning_of_line() || cursor.is_at_end_of_line())
        {
            break;
        }

        if cursor.is_word_start() {
            remaining -= 1;

            if remaining == 0 {
                return Ok(MotionRange {
                    origin,
                    destination: cursor.position(),
                    kind: MotionRangeKind::char_exclusive(),
                });
            }
        }
    }

    // Visual motions and trailing line breaks can land at EOF.
    if search == WordForwardSearch::Motion(CursorPolicy::AllowPastEnd)
        || (cursor.position() != origin && cursor.is_at_beginning_of_line())
    {
        return Ok(MotionRange {
            origin,
            destination: cursor.position(),
            kind: MotionRangeKind::char_exclusive(),
        });
    }

    if cursor.position() != origin {
        cursor.retreat();
    }

    Ok(MotionRange {
        origin,
        destination: cursor.position(),
        kind: MotionRangeKind::char_inclusive(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motion::MotionEndpoint::{Exclusive, Inclusive};
    use crate::motion::tests::motion_range;

    mod run_traversal {
        use super::*;

        #[test]
        fn finds_both_edges_from_inside_a_run() {
            for (input, origin, start, end) in [
                ("cafe\u{301}!", 2, 0, 5),
                ("foo::bar", 4, 3, 5),
                ("a \t b", 2, 1, 4),
                ("a😀😀", 3, 1, 5),
            ] {
                let text: Vec<u16> = input.encode_utf16().collect();
                let mut left =
                    GraphemeCursor::at(&text, Utf16Offset(origin)).unwrap();
                let mut right =
                    GraphemeCursor::at(&text, Utf16Offset(origin)).unwrap();

                left.move_to_run_start();
                right.move_past_run_end();

                assert_eq!(left.position(), Utf16Offset(start), "{input:?}");
                assert_eq!(right.position(), Utf16Offset(end), "{input:?}");
            }
        }

        #[test]
        fn each_line_break_is_a_separate_run() {
            let text: Vec<u16> = "a\r\n\r\nb".encode_utf16().collect();
            let mut cursor = GraphemeCursor::at(&text, Utf16Offset(1)).unwrap();

            cursor.move_past_run_end();
            assert_eq!(cursor.position(), Utf16Offset(3));

            cursor.move_to_run_start();
            assert_eq!(cursor.position(), Utf16Offset(3));

            cursor.move_past_run_end();
            assert_eq!(cursor.position(), Utf16Offset(5));
        }

        #[test]
        fn neither_direction_moves_at_eof() {
            let text: Vec<u16> = "one".encode_utf16().collect();
            let mut cursor = GraphemeCursor::at(&text, Utf16Offset(3)).unwrap();

            cursor.move_to_run_start();
            assert!(cursor.is_at_eof());

            cursor.move_past_run_end();
            assert!(cursor.is_at_eof());
        }
    }

    mod inner_word_range {
        use super::*;
        use TextObjectSearch::At;

        #[test]
        fn extensions_skip_at_most_one_line_break_before_the_next_run() {
            for ending in ["\n", "\r", "\r\n"] {
                let input = format!("one{ending}{ending}{ending}two three");
                let text: Vec<u16> = input.encode_utf16().collect();
                let width = ending.len() as u64;

                let second = inner_word_range(&text, At(Utf16Offset(1)), 2);
                let third = inner_word_range(&text, At(Utf16Offset(1)), 3);

                assert_eq!(
                    second,
                    Ok(Some(motion_range(0, 3 + 2 * width, Exclusive)))
                );
                assert_eq!(
                    third,
                    Ok(Some(motion_range(0, 6 + 3 * width, Exclusive)))
                );
            }
        }

        #[test]
        fn empty_first_object_keeps_its_anchor_when_extended() {
            let text: Vec<u16> = "one\r\n\r\n😀".encode_utf16().collect();
            let origin = Utf16Offset(5);

            let first = inner_word_range(&text, At(origin), 1);
            let second = inner_word_range(&text, At(origin), 2);
            let excess = inner_word_range(&text, At(origin), 3);

            assert_eq!(first, Ok(Some(motion_range(5, 5, Exclusive))));
            assert_eq!(second, Ok(Some(motion_range(5, 9, Exclusive))));
            assert_eq!(excess, Ok(None));
        }

        #[test]
        fn at_eof_only_an_empty_final_line_has_an_inner_word() {
            for input in ["", "one\n", "one\r\n"] {
                let text: Vec<u16> = input.encode_utf16().collect();
                let eof = text.len() as u64;

                let result = inner_word_range(&text, At(Utf16Offset(eof)), 1);

                assert_eq!(result, Ok(Some(motion_range(eof, eof, Exclusive))));
            }

            let text: Vec<u16> = "one".encode_utf16().collect();

            let result = inner_word_range(&text, At(Utf16Offset(3)), 1);

            assert_eq!(result, Ok(None));
        }

        #[test]
        fn counts_the_last_run_once_and_rejects_oversized_counts() {
            for (input, count) in
                [("one two", 3), ("one\r\ntwo", 2), ("one\r\n", 2)]
            {
                let text: Vec<u16> = input.encode_utf16().collect();
                let eof = text.len() as u64;

                let exact = inner_word_range(&text, At(Utf16Offset(1)), count);
                let excess =
                    inner_word_range(&text, At(Utf16Offset(1)), count + 1);

                assert_eq!(
                    exact,
                    Ok(Some(motion_range(0, eof, Exclusive))),
                    "{input:?}"
                );
                assert_eq!(excess, Ok(None), "{input:?}");
            }
        }

        #[test]
        fn validates_count_text_and_origin() {
            use WordMotionError::{InvalidCount, InvalidOrigin, InvalidUtf16};

            for (case, text, origin, count, expected) in [
                ("zero count", vec![], 0, 0, InvalidCount),
                (
                    "unpaired high surrogate",
                    vec![0x61, 0xd800],
                    0,
                    1,
                    InvalidUtf16,
                ),
                ("unpaired low surrogate", vec![0xdc00], 0, 1, InvalidUtf16),
                ("past EOF", vec![0x61], 2, 1, InvalidOrigin),
                (
                    "inside surrogate pair",
                    vec![0xd83d, 0xde00],
                    1,
                    1,
                    InvalidOrigin,
                ),
                (
                    "inside combining sequence",
                    vec![0x65, 0x301],
                    1,
                    1,
                    InvalidOrigin,
                ),
                ("inside CRLF", vec![13, 10], 1, 1, InvalidOrigin),
            ] {
                let result =
                    inner_word_range(&text, At(Utf16Offset(origin)), count);

                assert_eq!(
                    result,
                    Err(expected),
                    "{case}: {text:x?}, offset {origin}, count {count}"
                );
            }
        }

        #[test]
        fn selects_the_whole_punctuation_run() {
            let text: Vec<u16> = "foo::bar".encode_utf16().collect();

            let result = inner_word_range(&text, At(Utf16Offset(4)), 1);

            assert_eq!(
                result,
                Ok(Some(motion_range(3, 5, Exclusive))),
                "iw on foo:|:bar"
            );
        }
    }

    mod word_end_position {
        use super::*;
        use WordEndSearch::AfterOrigin;

        #[test]
        fn lands_on_the_last_grapheme_of_the_current_word() {
            let text: Vec<u16> = "one two".encode_utf16().collect();

            let result = word_end_position(
                &text,
                Utf16Offset(0),
                AfterOrigin,
                1,
                CursorPolicy::OnCharacter,
            );

            assert_eq!(result, Ok(motion_range(0, 2, Inclusive)));
        }

        #[test]
        fn e_skips_the_word_end_under_the_cursor_but_cw_counts_it() {
            let text: Vec<u16> = "one two".encode_utf16().collect();

            let e = word_end_position(
                &text,
                Utf16Offset(2),
                AfterOrigin,
                1,
                CursorPolicy::OnCharacter,
            );
            let cw = word_end_position(
                &text,
                Utf16Offset(2),
                WordEndSearch::AtOrAfterOrigin,
                1,
                CursorPolicy::OnCharacter,
            );

            assert_eq!(e, Ok(motion_range(2, 6, Inclusive)));
            assert_eq!(cw, Ok(motion_range(2, 2, Inclusive)));
        }

        #[test]
        fn starting_at_eof_never_retreats_to_the_last_grapheme() {
            let text: Vec<u16> = "one".encode_utf16().collect();

            for policy in
                [CursorPolicy::OnCharacter, CursorPolicy::AllowPastEnd]
            {
                let result = word_end_position(
                    &text,
                    Utf16Offset(3),
                    AfterOrigin,
                    1,
                    policy,
                );

                assert_eq!(result, Ok(motion_range(3, 3, Inclusive)));
            }
        }

        #[test]
        fn counted_e_skips_empty_lines_and_counts_the_word_ending_at_eof() {
            let text: Vec<u16> = "one\r\n\r\ntwo".encode_utf16().collect();

            for (count, destination) in [(2, 9), (3, 10)] {
                let result = word_end_position(
                    &text,
                    Utf16Offset(0),
                    AfterOrigin,
                    count,
                    CursorPolicy::AllowPastEnd,
                );

                assert_eq!(result, Ok(motion_range(0, destination, Inclusive)));
            }
        }

        #[test]
        fn count_two_stops_at_the_second_word_end_before_eof() {
            let text: Vec<u16> = "one two three".encode_utf16().collect();

            let result = word_end_position(
                &text,
                Utf16Offset(0),
                AfterOrigin,
                2,
                CursorPolicy::OnCharacter,
            );

            assert_eq!(result, Ok(motion_range(0, 6, Inclusive)));
        }

        #[test]
        fn stops_at_the_final_word_end_when_the_count_exceeds_remaining_words()
        {
            let text: Vec<u16> = "one two".encode_utf16().collect();

            let result = word_end_position(
                &text,
                Utf16Offset(4),
                AfterOrigin,
                2,
                CursorPolicy::OnCharacter,
            );

            assert_eq!(result, Ok(motion_range(4, 6, Inclusive)));
        }

        #[test]
        fn rejects_origin_inside_combining_sequence() {
            let text: Vec<u16> = "e\u{301}nd".encode_utf16().collect();

            let result = word_end_position(
                &text,
                Utf16Offset(1),
                AfterOrigin,
                1,
                CursorPolicy::OnCharacter,
            );

            assert_eq!(result, Err(WordMotionError::InvalidOrigin));
        }

        #[test]
        fn rejects_zero_count() {
            let result = word_end_position(
                &[],
                Utf16Offset(0),
                AfterOrigin,
                0,
                CursorPolicy::OnCharacter,
            );

            assert_eq!(result, Err(WordMotionError::InvalidCount));
        }

        #[test]
        fn rejects_unpaired_surrogates_after_the_word_end() {
            for surrogate in [0xd800, 0xdc00] {
                let text = [
                    u16::from(b'a'),
                    u16::from(b'b'),
                    u16::from(b' '),
                    surrogate,
                ];

                let result = word_end_position(
                    &text,
                    Utf16Offset(0),
                    AfterOrigin,
                    1,
                    CursorPolicy::OnCharacter,
                );

                assert_eq!(
                    result,
                    Err(WordMotionError::InvalidUtf16),
                    "unit {surrogate:#x}"
                );
            }
        }
    }

    mod word_forward_position {
        use super::*;

        const NORMAL: WordForwardSearch =
            WordForwardSearch::Motion(CursorPolicy::OnCharacter);
        const VISUAL: WordForwardSearch =
            WordForwardSearch::Motion(CursorPolicy::AllowPastEnd);

        #[test]
        fn adjacent_emoji_form_one_run_in_utf16_coordinates() {
            let text: Vec<u16> = "a😀😀b".encode_utf16().collect();

            let first = word_forward_position(&text, Utf16Offset(0), 1, NORMAL);
            let second =
                word_forward_position(&text, Utf16Offset(0), 2, NORMAL);

            assert_eq!(first, Ok(motion_range(0, 1, Exclusive)));
            assert_eq!(second, Ok(motion_range(0, 5, Exclusive)));
        }

        #[test]
        fn punctuation_and_emoji_are_separate_runs() {
            let text: Vec<u16> = "a.😀😀b".encode_utf16().collect();

            let result =
                word_forward_position(&text, Utf16Offset(0), 2, NORMAL);

            assert_eq!(result, Ok(motion_range(0, 2, Exclusive)));
        }

        #[test]
        fn forward_word_stops_at_han_after_punctuation() {
            let text: Vec<u16> = ".界字b".encode_utf16().collect();

            let result =
                word_forward_position(&text, Utf16Offset(0), 1, NORMAL);

            assert_eq!(result, Ok(motion_range(0, 1, Exclusive)));
        }

        #[test]
        fn han_and_emoji_are_separate_runs() {
            let text: Vec<u16> = "a界字😀b".encode_utf16().collect();

            let first = word_forward_position(&text, Utf16Offset(0), 1, NORMAL);
            let second =
                word_forward_position(&text, Utf16Offset(0), 2, NORMAL);

            assert_eq!(first, Ok(motion_range(0, 1, Exclusive)));
            assert_eq!(second, Ok(motion_range(0, 3, Exclusive)));
        }

        #[test]
        fn precomposed_accent_stays_in_latin_word() {
            let text: Vec<u16> = "café.x".encode_utf16().collect();

            let result =
                word_forward_position(&text, Utf16Offset(0), 1, NORMAL);

            assert_eq!(result, Ok(motion_range(0, 4, Exclusive)));
        }

        #[test]
        fn combining_accent_stays_with_its_base_character() {
            let text: Vec<u16> = "e\u{0301}.x".encode_utf16().collect();

            let result =
                word_forward_position(&text, Utf16Offset(0), 1, NORMAL);

            assert_eq!(result, Ok(motion_range(0, 2, Exclusive)));
        }

        #[test]
        fn zero_width_space_separates_words() {
            let text: Vec<u16> = "a\u{200b}b".encode_utf16().collect();

            let result =
                word_forward_position(&text, Utf16Offset(0), 1, NORMAL);

            assert_eq!(result, Ok(motion_range(0, 2, Exclusive)));
        }

        #[test]
        fn counted_w_treats_a_punctuation_run_as_one_word() {
            let text: Vec<u16> = "foo...bar_baz 42".encode_utf16().collect();

            let result =
                word_forward_position(&text, Utf16Offset(0), 2, NORMAL);

            assert_eq!(result, Ok(motion_range(0, 6, Exclusive)));
        }

        #[test]
        fn forward_word_stops_on_the_last_character_at_eof() {
            let text: Vec<u16> = "abc".encode_utf16().collect();

            let result =
                word_forward_position(&text, Utf16Offset(0), 1, NORMAL);

            assert_eq!(result, Ok(motion_range(0, 2, Inclusive)));
        }

        #[test]
        fn starting_at_eof_preserves_the_origin_and_endpoint_kind() {
            for input in ["", "one", "one\r\n"] {
                let text: Vec<u16> = input.encode_utf16().collect();
                let eof = text.len() as u64;

                let normal =
                    word_forward_position(&text, Utf16Offset(eof), 1, NORMAL);
                let visual =
                    word_forward_position(&text, Utf16Offset(eof), 1, VISUAL);

                assert_eq!(normal, Ok(motion_range(eof, eof, Inclusive)));
                assert_eq!(visual, Ok(motion_range(eof, eof, Exclusive)));
            }
        }

        #[test]
        fn counted_w_can_land_at_eof_after_the_last_word_start() {
            let text: Vec<u16> = "one\ncafe\u{301}".encode_utf16().collect();

            let first = word_forward_position(&text, Utf16Offset(0), 1, VISUAL);
            let second =
                word_forward_position(&text, Utf16Offset(0), 2, VISUAL);

            assert_eq!(first, Ok(motion_range(0, 4, Exclusive)));
            assert_eq!(second, Ok(motion_range(0, 9, Exclusive)));
        }

        #[test]
        fn forward_word_finding_a_final_word_start_is_exclusive() {
            let text: Vec<u16> = "one x".encode_utf16().collect();

            let result =
                word_forward_position(&text, Utf16Offset(1), 1, NORMAL);

            assert_eq!(result, Ok(motion_range(1, 4, Exclusive)));
        }

        #[test]
        fn forward_word_crosses_a_line_and_skips_indentation() {
            let text: Vec<u16> = "foo\n  bar".encode_utf16().collect();

            let result =
                word_forward_position(&text, Utf16Offset(0), 1, NORMAL);

            assert_eq!(result, Ok(motion_range(0, 6, Exclusive)));
        }

        #[test]
        fn empty_line_counts_as_one_word_stop() {
            for (input, empty_line, next_word) in [
                ("foo\n\nbar", 4, 5),
                ("foo\r\rbar", 4, 5),
                ("foo\r\n\r\nbar", 5, 7),
            ] {
                let text: Vec<u16> = input.encode_utf16().collect();

                let first =
                    word_forward_position(&text, Utf16Offset(0), 1, NORMAL);
                let second =
                    word_forward_position(&text, Utf16Offset(0), 2, NORMAL);

                assert_eq!(
                    first,
                    Ok(motion_range(0, empty_line, Exclusive)),
                    "w: {input:?}"
                );
                assert_eq!(
                    second,
                    Ok(motion_range(0, next_word, Exclusive)),
                    "2w: {input:?}"
                );
            }
        }

        #[test]
        fn forward_word_lands_on_a_trailing_empty_line() {
            for (input, empty_line) in
                [("foo\n", 4), ("foo\r", 4), ("foo\r\n", 5)]
            {
                let text: Vec<u16> = input.encode_utf16().collect();

                let result =
                    word_forward_position(&text, Utf16Offset(0), 1, NORMAL);

                assert_eq!(
                    result,
                    Ok(motion_range(0, empty_line, Exclusive)),
                    "{input:?}"
                );
            }
        }
    }

    mod word_backward_position {
        use super::*;

        #[test]
        fn backward_from_inside_a_word_lands_on_its_start() {
            let text: Vec<u16> = "foo bar".encode_utf16().collect();

            let result = word_backward_position(&text, Utf16Offset(6), 1);

            assert_eq!(result, Ok(motion_range(6, 4, Exclusive)));
        }

        #[test]
        fn only_word_starts_before_the_cursor_are_candidates() {
            let text: Vec<u16> = "foo bar baz".encode_utf16().collect();

            let inside = word_backward_position(&text, Utf16Offset(6), 1);
            let at_start = word_backward_position(&text, Utf16Offset(4), 1);

            assert_eq!(inside, Ok(motion_range(6, 4, Exclusive)));
            assert_eq!(at_start, Ok(motion_range(4, 0, Exclusive)));
        }

        #[test]
        fn counted_b_visits_each_word_class_run_once() {
            let text: Vec<u16> = "a..界字😀😀b".encode_utf16().collect();

            for (count, expected) in [(1, 5), (2, 3), (3, 1), (4, 0), (5, 0)] {
                let result =
                    word_backward_position(&text, Utf16Offset(9), count);

                assert_eq!(
                    result,
                    Ok(motion_range(9, expected, Exclusive)),
                    "{count}b"
                );
            }
        }

        #[test]
        fn crosses_indentation_and_stops_on_an_empty_line() {
            for (input, origin, empty_line) in [
                ("foo\n\n  bar", 7, 4),
                ("foo\r\r  bar", 7, 4),
                ("foo\r\n\r\n  bar", 9, 5),
            ] {
                let text: Vec<u16> = input.encode_utf16().collect();

                let first =
                    word_backward_position(&text, Utf16Offset(origin), 1);
                let second =
                    word_backward_position(&text, Utf16Offset(origin), 2);

                assert_eq!(
                    first,
                    Ok(motion_range(origin, empty_line, Exclusive)),
                    "{input:?}"
                );
                assert_eq!(
                    second,
                    Ok(motion_range(origin, 0, Exclusive)),
                    "{input:?}"
                );
            }
        }

        #[test]
        fn accepts_field_edges_as_origins() {
            for (input, origin, expected) in
                [("", 0, 0), ("a b", 0, 0), ("a b", 3, 2)]
            {
                let text: Vec<u16> = input.encode_utf16().collect();

                let result =
                    word_backward_position(&text, Utf16Offset(origin), 1);

                assert_eq!(
                    result,
                    Ok(motion_range(origin, expected, Exclusive)),
                    "{input:?}, {origin}"
                );
            }
        }

        #[test]
        fn rejects_origins_inside_a_grapheme_or_past_the_end() {
            for (input, origin) in [("😀", 1), ("e\u{0301}", 1), ("a", 2)] {
                let text: Vec<u16> = input.encode_utf16().collect();

                let result =
                    word_backward_position(&text, Utf16Offset(origin), 1);

                assert_eq!(
                    result,
                    Err(WordMotionError::InvalidOrigin),
                    "{input:?}"
                );
            }
        }

        #[test]
        fn rejects_zero_count() {
            let result = word_backward_position(&[], Utf16Offset(0), 0);

            assert_eq!(result, Err(WordMotionError::InvalidCount));
        }

        #[test]
        fn rejects_invalid_utf16_even_after_the_origin() {
            let text = [0x61, 0xd800];

            let result = word_backward_position(&text, Utf16Offset(0), 1);

            assert_eq!(result, Err(WordMotionError::InvalidUtf16));
        }
    }
}
