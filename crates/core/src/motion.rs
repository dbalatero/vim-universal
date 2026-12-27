//! Pure character-find planning in UTF-16 coordinates.
//!
//! Targets are printable ASCII and must occur at a grapheme start.
//! TODO: Consider matching precomposed accents: `e` matches `e\u{0301}`,
//! but not `\u{00E9}`. Preserve original UTF-16 offsets if normalizing comparisons.

use icu_properties::CodePointSetData;
use icu_properties::props::{ExtendedPictographic, RegionalIndicator};
use icu_segmenter::GraphemeClusterSegmenter;
use std::ops::{Range, RangeInclusive};

use crate::field_session::protocol::VisualSelection;
use crate::field_snapshot::FieldSnapshot;
use crate::grapheme::{
    Grapheme, GraphemeCursor, GraphemeError, Utf16Offset, logical_line_range,
    previous_line_end_before,
};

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

fn is_blank(unit: u16) -> bool {
    unit == u16::from(b' ') || unit == u16::from(b'\t')
}

impl MotionRange {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuoteTextObject {
    DoubleQuote,
    SingleQuote,
}

impl QuoteTextObject {
    fn closing_delimiter(self, opening: char) -> Option<char> {
        match (self, opening) {
            (Self::DoubleQuote, '"') => Some('"'),
            (Self::DoubleQuote, '“') => Some('”'),
            (Self::SingleQuote, '\'') => Some('\''),
            (Self::SingleQuote, '‘') => Some('’'),
            _ => None,
        }
    }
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
    let origin = search.origin();
    let right = match search {
        TextObjectSearch::At(position) => position,
        TextObjectSearch::Extend(selection) => selection.end(),
    };

    let mut cursor = GraphemeCursor::at(text, right)?.current_line_only();
    // Save the boundary just after r so we can check for an exact match later.
    let after_end = cursor.next_boundary();

    // If the left edge precedes this line, the selection spans multiple lines.
    cursor.move_to_line_start();
    if let TextObjectSearch::Extend(selection) = search
        && selection.start() < cursor.position()
    {
        return Ok(None);
    }

    // Scan from the start so we know which quotes open and close each pair.
    // In "a\"b" “c”, the escaped quote is text and “ must close with ”.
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

    let selected_quote = match search {
        TextObjectSearch::At(_) => false,
        TextObjectSearch::Extend(selection) => {
            let range = selection.start()..=selection.end();

            delimiters.iter().any(|g| range.contains(&g.offset()))
        }
    };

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

    // Handle missing neighboring pairs
    let Some(&[start, end]) = selected else {
        return Ok(None);
    };

    // Both edges must touch the delimiters for a repeat to include them.
    // "b[ar]"  ->  "[bar]"  ->  ["bar"]
    // A count of two goes straight to ["bar"].
    let already_selected = matches!(
        search,
        TextObjectSearch::Extend(selection)
            if selection.start() == start.end_offset()
                && after_end == Some(end.offset().as_usize())
    );
    let include_quotes = count > 1 || already_selected;

    // Use whole graphemes so combining marks stay with their quotes.
    let (mut origin, mut destination) = if include_quotes {
        (start.offset(), end.end_offset())
    } else {
        (start.end_offset(), end.offset())
    };

    if let TextObjectSearch::Extend(selection) = search
        && selected_quote
    {
        if selection.is_forward_selection() {
            origin = selection.start();
        } else {
            let Some(after_end) = after_end else {
                return Ok(None);
            };

            destination = Utf16Offset(after_end as u64);
        }
    }

    Ok(Some(MotionRange {
        origin,
        destination,
        kind: MotionRangeKind::char_exclusive(),
    }))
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

pub(crate) struct LineDeletion {
    /// Half-open UTF-16 range in the original snapshot.
    pub(crate) range: std::ops::Range<usize>,
    pub(crate) caret_after_deletion: Utf16Offset,
}

const CRLF: [u16; 2] = [b'\r' as u16, b'\n' as u16];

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
fn line_contents(text: &[u16], motion: &MotionRange) -> std::ops::Range<usize> {
    let start = motion.start().as_usize();
    let end = motion.end().as_usize();

    logical_line_range(text, start).start..logical_line_range(text, end).end
}

/// Preserve the first line's indent and the last line's ending for `cc`.
pub(crate) fn plan_line_change(
    text: &[u16],
    motion: &MotionRange,
) -> LineDeletion {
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

    LineDeletion {
        range: start..lines.end,
        caret_after_deletion: Utf16Offset(start as u64),
    }
}

/// Keep the original grapheme column on the surviving line when possible.
pub(crate) fn plan_line_deletion(
    text: &[u16],
    motion: &MotionRange,
) -> LineDeletion {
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

        return LineDeletion {
            range: line.start..next_start,
            caret_after_deletion: Utf16Offset(caret as u64),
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

        return LineDeletion {
            range: previous_end..text.len(),
            caret_after_deletion: Utf16Offset(caret as u64),
        };
    }

    // Deleting every line leaves an empty field.
    LineDeletion {
        range: 0..text.len(),
        caret_after_deletion: Utf16Offset(0),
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CursorPolicy {
    /// Clamp to the last grapheme of a nonempty line.
    OnCharacter,

    /// Allow the cursor at the boundary after the last grapheme.
    AllowPastEnd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PreferredColumn {
    /// A specific column offset
    Column(usize),

    /// Whatever the EOL column is, computed for the line in question
    EndOfLine,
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

            Ok(Some(MotionRange {
                origin,
                destination: cursor.position(),
                kind: MotionRangeKind::char_inclusive(),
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

    use MotionEndpoint::{Exclusive, Inclusive};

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

    fn motion_range(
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

    fn build_line_motion_range(origin: u64, destination: u64) -> MotionRange {
        MotionRange {
            origin: Utf16Offset(origin),
            destination: Utf16Offset(destination),
            kind: MotionRangeKind::Linewise,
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

    #[test]
    fn line_change_preserves_indentation_and_the_last_line_ending() {
        for (input, origin, count, range) in [
            (" \ta\r\n  b\r\nc", 2, 2, 2..8),
            ("  😀", 2, 1, 2..4),
            ("  a\n😀", 2, u32::MAX, 2..6),
            (" \t", 0, 1, 2..2),
            ("one\n\nthree", 4, 1, 4..4),
            (" \u{301}x", 0, 1, 0..3),
        ] {
            let text: Vec<_> = input.encode_utf16().collect();
            let snapshot = FieldSnapshot::new(&text, origin, 0).unwrap();

            let motion =
                current_lines_range(&snapshot, count).unwrap().unwrap();
            let plan = plan_line_change(&text, &motion);

            assert_eq!(
                plan.caret_after_deletion,
                Utf16Offset(range.start as u64)
            );
            assert_eq!(plan.range, range, "{input:?}");
        }
    }

    mod plan_line_deletion {
        use super::*;
        use crate::field_snapshot::FieldSnapshot;

        #[test]
        fn deletes_one_logical_line_and_preserves_the_grapheme_column() {
            for (input, origin, deleted, caret) in [
                ("one\ntwo\nthree", 5, 4..8, 5),
                ("one\ntwo", 5, 3..7, 1),
                ("one\r\ntwo\r\nthree", 6, 5..10, 6),
                ("one\r\ntwo", 6, 3..8, 1),
                ("one\rtwo", 2, 0..4, 2),
                ("long\nx", 3, 0..5, 0),
                ("😀x\na😀z", 2, 0..4, 1),
                ("abc\ne\u{301}x", 1, 0..4, 2),
                ("one\n\nthree", 4, 4..5, 4),
                ("one\n", 4, 3..4, 0),
                ("one", 1, 0..3, 0),
                ("", 0, 0..0, 0),
            ] {
                let text: Vec<_> = input.encode_utf16().collect();
                let snapshot = FieldSnapshot::new(&text, origin, 0).unwrap();

                let motion =
                    current_lines_range(&snapshot, 1).unwrap().unwrap();
                let plan = plan_line_deletion(&text, &motion);

                assert_eq!(plan.range, deleted, "{input:?}");
                assert_eq!(
                    plan.caret_after_deletion,
                    Utf16Offset(caret),
                    "{input:?}"
                );
            }
        }

        #[test]
        fn counted_deletion_keeps_the_original_column_and_stops_at_eof() {
            for (input, origin, count, deleted, caret) in [
                ("one\ntwo\nthree\nfour", 5, 2, 4..14, 5),
                ("one\r\ntwo\r\n\r\nfour", 6, 2, 5..12, 6),
                ("one\ntwo\nthree", 5, 2, 3..13, 1),
                ("one\ntwo\nthree", 5, u32::MAX, 3..13, 1),
                ("one\ntwo\n", 1, u32::MAX, 0..8, 0),
            ] {
                let text: Vec<_> = input.encode_utf16().collect();
                let snapshot = FieldSnapshot::new(&text, origin, 0).unwrap();

                let motion =
                    current_lines_range(&snapshot, count).unwrap().unwrap();
                let plan = plan_line_deletion(&text, &motion);

                assert_eq!(plan.range, deleted, "{input:?}");
                assert_eq!(
                    plan.caret_after_deletion,
                    Utf16Offset(caret),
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
        fn end_never_retreats_across_an_empty_destination_line() {
            for (input, origin, count, destination) in [
                ("abc\n\nxyz", 4, 1, 4),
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
