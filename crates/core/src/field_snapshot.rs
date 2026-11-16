#[expect(
    dead_code,
    reason = "Validated snapshot fields will be used by motion planning"
)]
pub struct Selection {
    start: u64,
    length: u64,
}

impl Selection {
    pub fn start(&self) -> u64 {
        self.start
    }

    pub fn length(&self) -> u64 {
        self.length
    }
}

#[derive(Debug, PartialEq)]
pub enum ValidationError {
    SelectionOutOfBounds,
    InvalidUtf16,
    SelectionSplitsSurrogatePair,
}

#[expect(
    dead_code,
    reason = "Validated snapshot fields will be used by motion planning"
)]
pub struct FieldSnapshot<'text> {
    text: &'text [u16],
    selection: Selection,
}

// Low surrogates are the second UTF-16 unit in a surrogate pair.
// A selection endpoint before one would split the encoded character.
const LOW_SURROGATE_RANGE: std::ops::RangeInclusive<u16> = 0xDC00..=0xDFFF;

impl<'text> FieldSnapshot<'text> {
    pub fn new(
        text: &'text [u16],
        start: u64,
        length: u64,
    ) -> Result<Self, ValidationError> {
        let end = start
            .checked_add(length)
            .ok_or(ValidationError::SelectionOutOfBounds)?;

        if end > text.len() as u64 {
            return Err(ValidationError::SelectionOutOfBounds);
        }

        // Validate UTF-16 chars
        for decoded in char::decode_utf16(text.iter().copied()) {
            decoded.map_err(|_| ValidationError::InvalidUtf16)?;
        }

        for offset in [start, end] {
            let index = offset as usize;

            if index < text.len() && LOW_SURROGATE_RANGE.contains(&text[index])
            {
                return Err(ValidationError::SelectionSplitsSurrogatePair);
            }
        }

        Ok(Self {
            text,
            selection: Selection { start, length },
        })
    }

    pub fn text(&self) -> &[u16] {
        self.text
    }

    pub fn selection(&self) -> &Selection {
        &self.selection
    }
}

#[cfg(test)]
mod tests {
    use super::{FieldSnapshot, ValidationError};

    #[test]
    fn rejects_selection_past_text_end() {
        let text: Vec<u16> = "hello".encode_utf16().collect();
        let result = FieldSnapshot::new(&text, 4, 2);

        assert!(matches!(result, Err(ValidationError::SelectionOutOfBounds)))
    }

    #[test]
    fn accepts_empty_text() {
        let result = FieldSnapshot::new(&[], 0, 0);

        assert!(result.is_ok());
    }

    #[test]
    fn accepts_caret_at_text_end() {
        let text: Vec<u16> = "hello".encode_utf16().collect();
        let result = FieldSnapshot::new(&text, 5, 0);

        assert!(result.is_ok());
    }

    #[test]
    fn rejects_selection_end_overflow() {
        let result = FieldSnapshot::new(&[], u64::MAX, 1);

        assert!(matches!(result, Err(ValidationError::SelectionOutOfBounds)))
    }

    #[test]
    fn rejects_unpaired_surrogate() {
        // Some characters have to fit in two UTF-16 units. This is half of a
        // character like that, and will be invalid UTF-16 without the 2nd half.
        let text = [0xD800];
        let result = FieldSnapshot::new(&text, 0, 0);

        assert!(matches!(result, Err(ValidationError::InvalidUtf16)))
    }

    #[test]
    fn accepts_paired_surrogate() {
        let text: Vec<u16> = "😀".encode_utf16().collect();
        let result = FieldSnapshot::new(&text, 0, 2);

        assert!(result.is_ok());
    }

    #[test]
    fn rejects_caret_inside_surrogate_pair() {
        let text: Vec<u16> = "😀".encode_utf16().collect();
        let result = FieldSnapshot::new(&text, 1, 0);

        assert!(matches!(
            result,
            Err(ValidationError::SelectionSplitsSurrogatePair)
        ))
    }

    #[test]
    fn rejects_selection_ending_inside_surrogate_pair() {
        let text: Vec<u16> = "😀".encode_utf16().collect();
        let result = FieldSnapshot::new(&text, 0, 1);

        assert!(matches!(
            result,
            Err(ValidationError::SelectionSplitsSurrogatePair)
        ))
    }
}
