//! Range and caret planning for linewise changes and deletions.

use icu_segmenter::GraphemeClusterSegmenter;

use super::{
    CRLF, CursorPolicy, DeletionPlan, LineMotionError, MotionRange,
    MotionRangeKind, is_blank,
};
use crate::field_snapshot::FieldSnapshot;
use crate::grapheme::{
    Utf16Offset, logical_line_range, previous_line_end_before,
};

fn next_line_start(text: &[u16], line_end: usize) -> usize {
    line_end
        + if text[line_end..].starts_with(&CRLF) {
            2
        } else {
            1
        }
}

pub(crate) fn current_lines_range(
    snapshot: &FieldSnapshot<'_>,
    count: u32,
) -> Result<Option<MotionRange>, LineMotionError> {
    if count == 0 {
        return Err(LineMotionError::InvalidCount);
    }

    let text = snapshot.text();
    let origin = snapshot.selection().start() as usize;
    let splits_crlf = origin > 0 && text[origin - 1..].starts_with(&CRLF);
    if snapshot.selection().length() != 0 || splits_crlf {
        return Err(LineMotionError::InvalidOrigin);
    }

    let mut line = logical_line_range(text, origin);
    if !GraphemeClusterSegmenter::new()
        .segment_utf16(&text[line.clone()])
        .any(|boundary| boundary == origin - line.start)
    {
        return Err(LineMotionError::InvalidOrigin);
    }

    // Counted dd/cc need at least one following line, then clamp at EOF.
    if count > 1 && line.end == text.len() {
        return Ok(None);
    }

    let mut destination = origin;
    for _ in 1..count {
        if line.end == text.len() {
            break;
        }
        destination = next_line_start(text, line.end);
        line = logical_line_range(text, destination);
    }

    Ok(Some(MotionRange {
        origin: Utf16Offset(origin as u64),
        destination: Utf16Offset(destination as u64),
        kind: MotionRangeKind::Linewise,
    }))
}

/// Content from the start of the first affected line to the end of the last.
pub(super) fn line_contents(
    text: &[u16],
    motion: &MotionRange,
) -> std::ops::Range<usize> {
    let start = motion.start().as_usize();
    let end = motion.end().as_usize();

    logical_line_range(text, start).start..logical_line_range(text, end).end
}

/// Preserve the first line's indent and the last line's ending for `cc`.
pub(crate) fn plan_line_change(
    text: &[u16],
    motion: &MotionRange,
) -> DeletionPlan {
    let lines = line_contents(text, motion);
    let first_line = &text[logical_line_range(text, lines.start)];
    let indent_len = first_line
        .iter()
        .copied()
        .take_while(|&unit| is_blank(unit))
        .count();

    // A space followed by a combining mark belongs to a single grapheme.
    let indent_end = GraphemeClusterSegmenter::new()
        .segment_utf16(first_line)
        .take_while(|&boundary| boundary <= indent_len)
        .last()
        .unwrap_or(0);
    let start = lines.start + indent_end;

    DeletionPlan {
        delete_range: start..lines.end,
        register_range: lines,
        caret_after_deletion: Some(Utf16Offset(start as u64)),
    }
}

/// Keep the original grapheme column on the surviving line when possible.
pub(crate) fn plan_line_deletion(
    text: &[u16],
    motion: &MotionRange,
) -> DeletionPlan {
    let line = line_contents(text, motion);
    let last_end = line.end;
    let origin = motion.origin.as_usize();
    let origin_start = logical_line_range(text, origin).start;

    let column = GraphemeClusterSegmenter::new()
        .segment_utf16(&text[origin_start..origin])
        .count()
        - 1;

    if last_end < text.len() {
        let next_start = next_line_start(text, last_end);
        let next_line = logical_line_range(text, next_start);

        // The next surviving line slides up to the start of the deletion.
        let caret = line.start
            + offset_at_grapheme_column(
                &text[next_line],
                column,
                CursorPolicy::OnCharacter,
            );

        return DeletionPlan {
            delete_range: line.start..next_start,
            register_range: line,
            caret_after_deletion: Some(Utf16Offset(caret as u64)),
        };
    }

    if let Some(previous_end) = previous_line_end_before(text, line.start) {
        let previous_line = logical_line_range(text, previous_end);
        let caret = previous_line.start
            + offset_at_grapheme_column(
                &text[previous_line],
                column,
                CursorPolicy::OnCharacter,
            );

        return DeletionPlan {
            delete_range: previous_end..text.len(),
            register_range: line,
            caret_after_deletion: Some(Utf16Offset(caret as u64)),
        };
    }

    // Deleting every line leaves an empty field.
    DeletionPlan {
        delete_range: 0..text.len(),
        register_range: line,
        caret_after_deletion: Some(Utf16Offset(0)),
    }
}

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
fn offset_at_grapheme_column(
    line: &[u16],
    column: usize,
    cursor_policy: CursorPolicy,
) -> usize {
    let mut last_start = 0;

    for (index, start) in GraphemeClusterSegmenter::new()
        .segment_utf16(line)
        .enumerate()
    {
        if start == line.len() && cursor_policy == CursorPolicy::OnCharacter {
            // The segmenter also yields the boundary past the last grapheme
            break;
        }

        if index == column {
            return start;
        }

        last_start = start;
    }

    last_start
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_change_preserves_indentation_and_the_last_line_ending() {
        for (input, origin, count, deleted, saved) in [
            (" \ta\r\n  b\r\nc", 2, 2, 2..8, 0..8),
            ("  😀", 2, 1, 2..4, 0..4),
            ("  a\n😀", 2, u32::MAX, 2..6, 0..6),
            (" \t", 0, 1, 2..2, 0..2),
            ("one\n\nthree", 4, 1, 4..4, 4..4),
            (" \u{301}x", 0, 1, 0..3, 0..3),
        ] {
            let text: Vec<_> = input.encode_utf16().collect();
            let snapshot = FieldSnapshot::new(&text, origin, 0).unwrap();

            let motion =
                current_lines_range(&snapshot, count).unwrap().unwrap();
            let plan = plan_line_change(&text, &motion);

            assert_eq!(
                plan.caret_after_deletion,
                Some(Utf16Offset(deleted.start as u64))
            );
            assert_eq!(plan.delete_range, deleted, "{input:?}");
            assert_eq!(plan.register_range, saved, "{input:?}");
        }
    }

    mod plan_line_deletion {
        use super::*;

        #[test]
        fn deletes_one_logical_line_and_preserves_the_grapheme_column() {
            for (input, origin, deleted, saved, caret) in [
                ("one\ntwo\nthree", 5, 4..8, 4..7, 5),
                ("one\ntwo", 5, 3..7, 4..7, 1),
                ("one\r\ntwo\r\nthree", 6, 5..10, 5..8, 6),
                ("one\r\ntwo", 6, 3..8, 5..8, 1),
                ("one\rtwo", 2, 0..4, 0..3, 2),
                ("long\nx", 3, 0..5, 0..4, 0),
                ("😀x\na😀z", 2, 0..4, 0..3, 1),
                ("abc\ne\u{301}x", 1, 0..4, 0..3, 2),
                ("one\n\nthree", 4, 4..5, 4..4, 4),
                ("one\n", 4, 3..4, 4..4, 0),
                ("one", 1, 0..3, 0..3, 0),
                ("", 0, 0..0, 0..0, 0),
            ] {
                let text: Vec<_> = input.encode_utf16().collect();
                let snapshot = FieldSnapshot::new(&text, origin, 0).unwrap();

                let motion =
                    current_lines_range(&snapshot, 1).unwrap().unwrap();
                let plan = plan_line_deletion(&text, &motion);

                assert_eq!(plan.delete_range, deleted, "{input:?}");
                assert_eq!(plan.register_range, saved, "{input:?}");
                assert_eq!(
                    plan.caret_after_deletion,
                    Some(Utf16Offset(caret)),
                    "{input:?}"
                );
            }
        }

        #[test]
        fn counted_deletion_keeps_the_original_column_and_stops_at_eof() {
            for (input, origin, count, deleted, saved, caret) in [
                ("one\ntwo\nthree\nfour", 5, 2, 4..14, 4..13, 5),
                ("one\r\ntwo\r\n\r\nfour", 6, 2, 5..12, 5..10, 6),
                ("one\ntwo\nthree", 5, 2, 3..13, 4..13, 1),
                ("one\ntwo\nthree", 5, u32::MAX, 3..13, 4..13, 1),
                ("one\ntwo\n", 1, u32::MAX, 0..8, 0..8, 0),
            ] {
                let text: Vec<_> = input.encode_utf16().collect();
                let snapshot = FieldSnapshot::new(&text, origin, 0).unwrap();

                let motion =
                    current_lines_range(&snapshot, count).unwrap().unwrap();
                let plan = plan_line_deletion(&text, &motion);

                assert_eq!(plan.delete_range, deleted, "{input:?}");
                assert_eq!(plan.register_range, saved, "{input:?}");
                assert_eq!(
                    plan.caret_after_deletion,
                    Some(Utf16Offset(caret)),
                    "{input:?}"
                );
            }
        }
    }

    mod current_lines_range {
        use super::*;

        #[test]
        fn rejects_zero_lines() {
            let text: Vec<_> = "abc".encode_utf16().collect();
            let snapshot = FieldSnapshot::new(&text, 0, 0).unwrap();

            assert!(matches!(
                current_lines_range(&snapshot, 0),
                Err(LineMotionError::InvalidCount)
            ));
        }

        #[test]
        fn requires_a_collapsed_caret_on_a_grapheme_boundary() {
            for (input, start, length) in
                [("e\u{301}x", 1, 0), ("a\r\nb", 2, 0), ("abc", 0, 1)]
            {
                let text: Vec<_> = input.encode_utf16().collect();
                let snapshot =
                    FieldSnapshot::new(&text, start, length).unwrap();
                assert!(matches!(
                    current_lines_range(&snapshot, 1),
                    Err(LineMotionError::InvalidOrigin)
                ));
            }
        }

        #[test]
        fn counted_motion_on_the_last_line_has_no_target() {
            let text: Vec<_> = "one\ntwo".encode_utf16().collect();
            let snapshot = FieldSnapshot::new(&text, 5, 0).unwrap();

            let motion = current_lines_range(&snapshot, 2);

            assert_eq!(motion, Ok(None));
        }
    }
}
