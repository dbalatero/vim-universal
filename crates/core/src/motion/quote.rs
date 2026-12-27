use super::{MotionRange, MotionRangeKind, TextObjectSearch, WordMotionError};
use crate::{
    field_session::protocol::VisualSelection,
    grapheme::{Grapheme, GraphemeCursor, Utf16Offset},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuoteTextObject {
    DoubleQuote,
    SingleQuote,
    Backtick,
}

impl QuoteTextObject {
    fn closing_delimiter(self, opening: char) -> Option<char> {
        match (self, opening) {
            (Self::DoubleQuote, '"') => Some('"'),
            (Self::DoubleQuote, '“') => Some('”'),
            (Self::SingleQuote, '\'') => Some('\''),
            (Self::SingleQuote, '‘') => Some('’'),
            (Self::Backtick, '`') => Some('`'),
            _ => None,
        }
    }
}

struct QuoteDelimiters<'text>(Vec<Grapheme<'text>>);

impl<'text> QuoteDelimiters<'text> {
    /// Collects quote delimiters from the start of the cursor's logical line.
    ///
    /// # Example
    ///
    /// Each arrow marks a returned `Grapheme` at the UTF-16 offset below it.
    /// The escaped quote between a and b is skipped.
    ///
    /// ```text
    /// "a\"b" “c”
    /// ↑    ↑ ↑ ↑
    /// 0    5 7 9   UTF-16 offsets if the line starts at 0
    /// ```
    fn scan(
        cursor: GraphemeCursor<'text>,
        text_object: QuoteTextObject,
    ) -> Self {
        let mut cursor = cursor.current_line_only();

        // Scan from the start so we know which quotes open and close each pair.
        cursor.move_to_line_start();

        let mut delimiters = Vec::new();
        let mut closing = None;
        let mut backslash_escaped = false;

        while let Some(grapheme) = cursor.current() {
            let ch = grapheme.first_char();

            if !backslash_escaped {
                if closing == Some(ch) {
                    delimiters.push(grapheme);
                    closing = None;
                } else if closing.is_none()
                    && let Some(end) = text_object.closing_delimiter(ch)
                {
                    delimiters.push(grapheme);
                    closing = Some(end);
                }
            }

            // An odd number of consecutive backslashes escapes the next quote.
            backslash_escaped = ch == '\\' && !backslash_escaped;
            cursor.advance();
        }

        Self(delimiters)
    }

    fn find_pair(
        &self,
        search: TextObjectSearch,
    ) -> Option<[Grapheme<'text>; 2]> {
        let delimiters = &self.0;
        let origin = search.origin();

        let cursor_quote = delimiters
            .binary_search_by_key(&origin, |g| g.offset())
            .ok();

        // First try complete pairs. Either delimiter belongs to its pair.
        // "one" "t|wo"  ->  "one" "[two]"
        let (pairs, _) = delimiters.as_chunks::<2>();
        let selected = if let TextObjectSearch::Extend(selection) = search
            && let Some(index) = cursor_quote
        {
            // already on a delimiter here, so we find the neighboring pair
            if selection.is_forward_selection() {
                delimiters[index + 1..].first_chunk::<2>()
            } else {
                delimiters[..index].last_chunk::<2>()
            }
        } else {
            pairs
                .iter()
                .find(|&&[start, end]| {
                    (start.offset()..=end.offset()).contains(&origin)
                })
                .or_else(|| {
                    // Between pairs, use the two neighboring delimiters.
                    // "one" a|nd "two"  ->  "one"[ and ]"two"
                    delimiters.array_windows::<2>().find(|&&[start, end]| {
                        start.offset() < origin && origin < end.offset()
                    })
                })
                // Before the first pair, look ahead. After the last pair, give up.
                // |say "one"  ->  say "[one]"
                .or_else(|| {
                    pairs.first().filter(|&&[start, _]| origin < start.offset())
                })
        };

        selected.copied()
    }

    fn intersects(&self, selection: VisualSelection) -> bool {
        let range = selection.start()..=selection.end();

        self.0.iter().any(|g| range.contains(&g.offset()))
    }
}

/// Resolve an inner quote on one logical line. The UTF-16 end is exclusive.
/// An empty pair can yield a zero-length range. No matching pair yields None.
/// In the examples below, | marks the caret and brackets mark selected text.
pub(crate) fn inner_quote_range(
    text: &[u16],
    search: TextObjectSearch,
    text_object: QuoteTextObject,
    count: usize,
) -> Result<Option<MotionRange>, WordMotionError> {
    if count == 0 {
        return Err(WordMotionError::InvalidCount);
    }

    // The active cursor chooses the pair. For a backward selection of
    // "[bar]", the cursor is on b, but the rightmost grapheme is still r.
    let right = match search {
        TextObjectSearch::At(position) => position,
        TextObjectSearch::Extend(selection) => selection.end(),
    };

    let mut cursor = GraphemeCursor::at(text, right)?.current_line_only();

    // Save the boundary just after r so we can check for an exact match later.
    let after_end = cursor
        .next_boundary()
        .map(|offset| Utf16Offset(offset as u64));

    // If the left edge precedes this line, the selection spans multiple lines.
    cursor.move_to_line_start();
    if let TextObjectSearch::Extend(selection) = search
        && selection.start() < cursor.position()
    {
        return Ok(None);
    }

    let delimiters = QuoteDelimiters::scan(cursor, text_object);

    let Some([start, end]) = delimiters.find_pair(search) else {
        // Handle missing neighboring pairs
        return Ok(None);
    };

    // Both edges must touch the delimiters for a repeat to include them.
    // "b[ar]"  ->  "[bar]"  ->  ["bar"]
    // A count of two goes straight to ["bar"].
    let already_selected = matches!(
        search,
        TextObjectSearch::Extend(selection)
            if selection.start() == start.end_offset()
                && after_end == Some(end.offset())
    );
    let include_quotes = count > 1 || already_selected;

    // Use whole graphemes so combining marks stay with their quotes.
    let (mut origin, mut destination) = if include_quotes {
        (start.offset(), end.end_offset())
    } else {
        (start.end_offset(), end.offset())
    };

    if let TextObjectSearch::Extend(selection) = search
        && delimiters.intersects(selection)
    {
        if selection.is_forward_selection() {
            origin = selection.start();
        } else {
            let Some(after_end) = after_end else {
                return Ok(None);
            };

            destination = after_end;
        }
    }

    Ok(Some(MotionRange {
        origin,
        destination,
        kind: MotionRangeKind::char_exclusive(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motion::MotionEndpoint::Exclusive;
    use crate::motion::tests::motion_range;

    mod inner_quote_range {
        use super::*;
        use TextObjectSearch::At;

        #[test]
        fn keeps_combining_marks_with_both_quote_delimiters() {
            // Neovim includes the opening quote's mark in the inner text.
            // Keep our range endpoints on grapheme boundaries instead.
            let text: Vec<u16> =
                "a\"\u{301}x\"\u{301}b".encode_utf16().collect();
            let origin = Utf16Offset(3);
            let quote = QuoteTextObject::DoubleQuote;

            let inner = inner_quote_range(&text, At(origin), quote, 1);
            let quoted = inner_quote_range(&text, At(origin), quote, 2);

            assert_eq!(inner, Ok(Some(motion_range(3, 4, Exclusive))));
            assert_eq!(quoted, Ok(Some(motion_range(1, 6, Exclusive))));
        }

        // Stock Neovim, default 'quoteescape'. | marks the caret.
        // Expected bounds are document-relative UTF-16 offsets, end exclusive.
        macro_rules! case {
            ($name:ident, $input:expr, $count:expr, $bounds:expr) => {
                case!(DoubleQuote, $name, $input, $count, $bounds);
            };
            ($pair:ident, $name:ident, $input:expr, $count:expr, $bounds:expr) => {
                #[test]
                fn $name() {
                    let (before, after) = $input.split_once('|').unwrap();
                    let origin =
                        Utf16Offset(before.encode_utf16().count() as u64);
                    let text: Vec<u16> = before
                        .encode_utf16()
                        .chain(after.encode_utf16())
                        .collect();

                    let result = inner_quote_range(
                        &text,
                        At(origin),
                        QuoteTextObject::$pair,
                        $count,
                    );

                    let bounds: Option<(u64, u64)> = $bounds;
                    let expected = bounds.map(|(start, end)| {
                        motion_range(start, end, Exclusive)
                    });

                    let pair = stringify!($pair);
                    assert_eq!(result, Ok(expected), "{pair} on {:?}", $input);
                }
            };
        }

        case!(inside, r#"say "t|wo"."#, 1, Some((5, 8)));
        case!(opening_quote, r#"say |"two"."#, 1, Some((5, 8)));
        case!(closing_quote, r#"say "two|"."#, 1, Some((5, 8)));
        case!(before_first_pair, r#"|say "two"."#, 1, Some((5, 8)));
        case!(after_final_pair, r#""two" en|d"#, 1, None);
        case!(between_pairs, r#""one" a|nd "two""#, 1, Some((5, 10)));
        case!(
            later_opening_quote,
            r#""one" and |"two""#,
            1,
            Some((11, 14))
        );
        case!(
            later_closing_quote,
            r#""one" and "two|""#,
            1,
            Some((11, 14))
        );
        case!(adjacent_pairs, r#""one"|"two""#, 1, Some((6, 9)));
        case!(empty_pair_from_open, r#"|""."#, 1, Some((1, 1)));
        case!(empty_pair_from_close, r#""|"."#, 1, Some((1, 1)));
        case!(whitespace_in_pair, " \" | \t\" ", 1, Some((2, 5)));
        case!(single_character, r#""|x""#, 1, Some((1, 2)));
        case!(
            punctuation_and_single_quotes,
            r#""x |'y' (z)""#,
            1,
            Some((1, 10))
        );
        case!(empty_line, "|", 1, None);
        case!(single_quotes_only, "‘|x’", 1, None);
        case!(smart_opening, "‘x’ |“y”", 1, Some((5, 6)));
        case!(smart_count, "😀 “h|i”", 4, Some((3, 7)));
        case!(smart_empty, "a |“”", 1, Some((3, 3)));
        case!(smart_split_pair, "“|x\ny”", 1, None);
        case!(
            smart_after_straight,
            r#""one" and “t|wo”"#,
            1,
            Some((11, 14))
        );
        case!(
            straight_after_smart,
            r#"“one” and "t|wo""#,
            1,
            Some((11, 14))
        );
        case!(smart_requires_matching_close, r#"“|abc""#, 1, None);
        case!(escaped_smart_close, r#"“a\”|b”"#, 1, Some((1, 5)));
        case!(unmatched_quote, r#""|abc"#, 1, None);
        case!(unmatched_last_quote, r#""one" then |"two"#, 1, None);
        case!(inside_after_empty_pair, r#"""what|ever""#, 1, Some((2, 10)));
        case!(count_after_empty_pair, r#"""what|ever""#, 2, Some((1, 11)));
        case!(escaped_quote, r#""a \"b|\" c""#, 1, Some((1, 10)));
        case!(on_escaped_quote, r#""a \|"b""#, 1, Some((1, 6)));
        case!(even_backslashes, r#""|x\\" next "y""#, 1, Some((1, 4)));
        case!(odd_backslashes, r#""|x\\\"y""#, 1, Some((1, 7)));
        case!(unicode_offsets, r#"😀 "é|👩‍💻!""#, 1, Some((4, 12)));
        case!(pair_on_following_line, "|x\n\"two\"", 1, None);
        case!(pair_on_previous_line, "\"two\"\n|x", 1, None);
        case!(split_pair, "\"|x\ny\"", 1, None);
        case!(later_line, "😀\n\"t|wo\"\nend", 1, Some((4, 7)));
        case!(count_two, r#"  "o|ne"  "two" "#, 2, Some((2, 7)));
        case!(
            count_four,
            r#""|one" "two" "three" "four""#,
            4,
            Some((0, 5))
        );
        case!(count_between_pairs, r#""one" a|nd "two""#, 2, Some((4, 11)));
        case!(count_empty_pair, r#" |"" "#, 2, Some((1, 3)));
        case!(count_unmatched, r#"|x "y"#, 4, None);
        // Adapter-specific positions and line endings.
        case!(later_crlf_line, "😀\r\n\"t|wo\"", 1, Some((5, 8)));
        case!(split_pair_at_cr, "\"|x\ry\"", 1, None);
        case!(split_pair_at_crlf, "\"|x\r\ny\"", 1, None);
        case!(at_document_end, "\"two\"|", 1, None);

        case!(SingleQuote, single_inside, "say 't|wo'.", 1, Some((5, 8)));
        case!(SingleQuote, single_closing, "say 'two|'.", 1, Some((5, 8)));
        case!(SingleQuote, single_empty, "'|'", 1, Some((1, 1)));
        case!(SingleQuote, single_escaped, r"'don\'|t'", 1, Some((1, 7)));
        case!(SingleQuote, single_count, "'|one' 'two'", 4, Some((0, 5)));
        case!(SingleQuote, single_split_pair, "'|x\ny'", 1, None);
        case!(SingleQuote, ignores_double_quotes, r#""|x" “y”"#, 1, None);

        // Smart quotes extend stock Neovim's i' behavior.
        case!(SingleQuote, smart_single, "😀 ‘h|i’", 1, Some((4, 6)));
        case!(SingleQuote, smart_single_count, "😀 ‘h|i’", 2, Some((3, 7)));
        case!(SingleQuote, smart_single_wrong_close, "‘|abc'", 1, None);
        case!(SingleQuote, straight_single_wrong_close, "'|abc’", 1, None);

        #[test]
        fn validates_count_text_and_origin() {
            use WordMotionError::{InvalidCount, InvalidOrigin, InvalidUtf16};

            for (text, origin, count, expected) in [
                (vec![], 0, 0, InvalidCount),
                (vec![0x22, 0x61, 0x22, 0xd800], 1, 1, InvalidUtf16),
                (vec![0xdc00], 0, 1, InvalidUtf16),
                (vec![], 1, 1, InvalidOrigin),
                (vec![0xd83d, 0xde00], 1, 1, InvalidOrigin),
                (vec![0x65, 0x301], 1, 1, InvalidOrigin),
                (vec![13, 10], 1, 1, InvalidOrigin),
            ] {
                let result = inner_quote_range(
                    &text,
                    At(Utf16Offset(origin)),
                    QuoteTextObject::DoubleQuote,
                    count,
                );

                assert_eq!(
                    result,
                    Err(expected),
                    "{text:x?} at {origin}, count {count}"
                );
            }
        }
    }
}
