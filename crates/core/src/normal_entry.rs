use icu_segmenter::GraphemeClusterSegmenter;

use crate::{
    field_snapshot::FieldSnapshot, grapheme::Utf16Offset,
    motion::logical_line_range,
};

#[derive(Debug, PartialEq, Eq)]
pub enum NormalEntryError {
    InvalidCaretPosition,
}

pub(crate) fn plan_normal_entry_caret(
    snapshot: &FieldSnapshot<'_>,
) -> Result<Utf16Offset, NormalEntryError> {
    let caret = snapshot.selection().start() + snapshot.selection().length();

    if caret == 0 {
        return Ok(Utf16Offset(0));
    }

    let segmenter = GraphemeClusterSegmenter::new();
    let mut previous_boundary = None;

    for boundary in segmenter.segment_utf16(snapshot.text()) {
        let boundary = boundary as u64;

        if boundary == caret {
            let line = logical_line_range(snapshot.text(), boundary as usize);
            let position = previous_boundary
                .filter(|previous| *previous >= line.start as u64)
                // leave the caret in place if we're at the beginning of a line
                .unwrap_or(caret);

            return Ok(Utf16Offset(position));
        }

        if boundary > caret {
            // If we reach one pas the caret without finding an equal boundary
            // above, that means the caret is inside a grapheme, which is an
            // illegal position.
            return Err(NormalEntryError::InvalidCaretPosition);
        }

        previous_boundary = Some(boundary);
    }

    Err(NormalEntryError::InvalidCaretPosition)
}

#[cfg(test)]
mod tests {
    use super::*;

    mod plan_normal_entry_caret {
        use super::*;

        #[test]
        fn moves_back_one_character_from_insert_caret() {
            let text: Vec<u16> = "abc".encode_utf16().collect();
            let snapshot = FieldSnapshot::new(&text, 2, 0).unwrap();

            assert_eq!(plan_normal_entry_caret(&snapshot), Ok(Utf16Offset(1)));
        }

        #[test]
        fn stays_at_start_of_first_line() {
            let text: Vec<u16> = "abc".encode_utf16().collect();
            let snapshot = FieldSnapshot::new(&text, 0, 0).unwrap();

            assert_eq!(plan_normal_entry_caret(&snapshot), Ok(Utf16Offset(0)));
        }

        #[test]
        fn handles_selection_with_length() {
            let text: Vec<u16> = "abcde".encode_utf16().collect();
            let snapshot = FieldSnapshot::new(&text, 1, 3).unwrap();

            assert_eq!(plan_normal_entry_caret(&snapshot), Ok(Utf16Offset(3)));
        }

        #[test]
        fn moves_back_over_a_whole_emoji() {
            let text: Vec<u16> = "a😀b".encode_utf16().collect();
            let snapshot = FieldSnapshot::new(&text, 3, 0).unwrap();

            assert_eq!(plan_normal_entry_caret(&snapshot), Ok(Utf16Offset(1)));
        }

        #[test]
        fn rejects_caret_inside_combining_sequence() {
            let text: Vec<u16> = "e\u{301}".encode_utf16().collect();
            let snapshot = FieldSnapshot::new(&text, 1, 0).unwrap();

            assert_eq!(
                plan_normal_entry_caret(&snapshot),
                Err(NormalEntryError::InvalidCaretPosition)
            );
        }

        #[test]
        fn stays_at_start_of_second_line() {
            let text: Vec<u16> = "a\nb".encode_utf16().collect();
            let snapshot = FieldSnapshot::new(&text, 2, 0).unwrap();

            assert_eq!(plan_normal_entry_caret(&snapshot), Ok(Utf16Offset(2)));
        }

        #[test]
        fn stays_at_start_of_line_after_crlf() {
            let text: Vec<u16> = "a\r\nb".encode_utf16().collect();
            let snapshot = FieldSnapshot::new(&text, 3, 0).unwrap();

            assert_eq!(plan_normal_entry_caret(&snapshot), Ok(Utf16Offset(3)));
        }

        #[test]
        fn empty_field_keeps_caret_at_zero() {
            let snapshot = FieldSnapshot::new(&[], 0, 0).unwrap();

            assert_eq!(plan_normal_entry_caret(&snapshot), Ok(Utf16Offset(0)));
        }
    }
}
