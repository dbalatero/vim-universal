//! Platform-neutral inputs, outputs, and identities for field sessions.

use std::ops::Range;

use crate::{
    field_snapshot::FieldSnapshot,
    grapheme::{GraphemeCursor, Utf16Offset},
    motion::{
        MotionEndpoint, MotionRange, MotionRangeKind, caret_grapheme_column,
        characterwise_range,
    },
    user_facing_notice::UserFacingNotice,
};

/// Identifies one interaction with a focused field. A fresh session needs a
/// fresh ID so replies from a retired session cannot affect its replacement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldSessionId(pub u64);

/// Adapter-assigned key event ID, unique within its field session.
/// Lets Rust refer to retained native input for delivery or discard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputId(pub u64);

/// Rust-assigned platform request ID, unique within its field session.
/// Paired with the session ID to correlate replies with outstanding work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OperationId(pub u64);

/// Given a key press passed into Rust, what should we return to the platform
/// (Swift) to do with the key?
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyHandlingDecision {
    /// Let the host application (macOS/etc) receive the event normally.
    PassThrough,

    /// Suppress the event; no native event retention is needed.
    Consume,

    /// Suppress and retain the native event. Rust queues its key and ID
    /// and will later instruct the adapter to deliver or discard it.
    Defer,
}

/// Immediate decision for this key, plus the resulting session update.
pub struct KeyResponse {
    /// What should the platform adapter do with the key press?
    pub decision: KeyHandlingDecision,

    /// What UI state/platform work needs to happen as a result of this key
    /// press?
    pub update: FieldSessionUpdate,
}

/// UI state and ordered platform requests produced by a session event.
pub struct FieldSessionUpdate {
    pub ui_state: UiState,
    pub requests: Vec<PlatformRequest>,
    pub failure: Option<FieldSessionFailure>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Insert,
    Normal,
    Visual(VisualSelection),
}

impl Mode {
    pub fn is_visual(&self) -> bool {
        matches!(self, Self::Visual(_))
    }
}

/// What the platform adapter should display after a session event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiState {
    pub mode: Mode,

    /// Unfinished command input, such as "3f"; empty once complete or canceled.
    pub pending_input: String,

    /// Feedback for the user. Unlike an update's failure, it survives replies
    /// until the next user input or the end of the session.
    pub notice: Option<UserFacingNotice>,
}

/// Which way to step through the host application's edit history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HistoryDirection {
    Undo,
    Redo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct VisualSelection {
    /// Where the selection starts from
    anchor: Utf16Offset,

    /// Where the active endpoint is
    cursor: Utf16Offset,
}

impl VisualSelection {
    pub(super) fn at(position: Utf16Offset) -> Self {
        Self {
            anchor: position,
            cursor: position,
        }
    }

    pub(crate) fn anchor(&self) -> Utf16Offset {
        self.anchor
    }

    pub(crate) fn cursor(&self) -> Utf16Offset {
        self.cursor
    }

    pub(super) fn with_cursor(self, cursor: Utf16Offset) -> Self {
        Self { cursor, ..self }
    }

    pub(super) fn is_single_grapheme(&self) -> bool {
        self.anchor == self.cursor
    }

    pub(crate) fn is_forward_selection(&self) -> bool {
        self.anchor <= self.cursor
    }

    pub(crate) fn start(&self) -> Utf16Offset {
        self.anchor.min(self.cursor)
    }

    pub(crate) fn end(&self) -> Utf16Offset {
        self.anchor.max(self.cursor)
    }

    pub(super) fn select_range(
        self,
        range: MotionRange,
        text: &[u16],
    ) -> Option<Self> {
        if range.kind == MotionRangeKind::char_exclusive()
            && range.origin == range.destination
        {
            return Some(self);
        }

        let end = match range.kind {
            MotionRangeKind::Characterwise(MotionEndpoint::Inclusive) => {
                range.destination
            }
            MotionRangeKind::Characterwise(MotionEndpoint::Exclusive) => {
                let cursor =
                    GraphemeCursor::at(text, range.destination).ok()?;
                cursor.previous()?.offset()
            }
            MotionRangeKind::Linewise => return None,
        };

        let (anchor, cursor) = if self.is_forward_selection() {
            (range.origin, end)
        } else {
            (end, range.origin)
        };

        Some(Self { anchor, cursor })
    }

    pub(super) fn expand_to_range(
        self,
        range: MotionRange,
        text: &[u16],
    ) -> Option<Self> {
        let expanded = self.select_range(range, text)?;

        if self.is_single_grapheme() {
            Some(expanded)
        } else {
            Some(self.with_cursor(expanded.cursor))
        }
    }

    pub(super) fn native_range(&self, text: &[u16]) -> Option<Range<usize>> {
        caret_grapheme_column(text, self.anchor).ok()?;

        if self.cursor != self.anchor {
            caret_grapheme_column(text, self.cursor).ok()?;
        }

        Some(characterwise_range(
            text,
            self.anchor,
            self.cursor,
            MotionEndpoint::Inclusive,
        ))
    }

    pub(super) fn matches_snapshot(
        &self,
        snapshot: &FieldSnapshot<'_>,
    ) -> bool {
        let observed = snapshot.selection();

        self.native_range(snapshot.text()).is_some_and(|range| {
            observed.start() == range.start as u64
                && observed.length() == range.len() as u64
        })
    }
}

/// Defines work that the platform adapter needs to do on behalf of a field session
#[derive(Debug)]
pub(crate) enum PlatformRequest {
    /// Acquire the field's text and selection, then report a snapshot reply
    /// back
    ReadFieldSnapshot {
        session_id: FieldSessionId,
        operation_id: OperationId,
    },
    /// Highlight a UTF-16 range without changing the selection or replying.
    HighlightRange {
        session_id: FieldSessionId,
        start: Utf16Offset,
        length: u64,
    },
    /// Set a UTF-16 range. A zero length places the caret at `start`.
    SetSelection {
        session_id: FieldSessionId,
        operation_id: OperationId,
        start: Utf16Offset,
        length: u64,
    },
    /// Delete `length` UTF-16 code units beginning at `start`.
    DeleteRange {
        session_id: FieldSessionId,
        operation_id: OperationId,
        start: Utf16Offset,
        length: u64,
    },
    /// Replace `length` UTF-16 units at `start` with the supplied UTF-16 text.
    /// The replacement may be shorter or longer than the original range.
    ReplaceRange {
        session_id: FieldSessionId,
        operation_id: OperationId,
        start: Utf16Offset,
        length: u64,
        replacement: Vec<u16>,
    },
    DiscardInputs {
        session_id: FieldSessionId,
        input_ids: Vec<InputId>,
    },
    /// Deliver these adapter-held inputs in order to the original field.
    /// If the adapter definitively refuses the whole batch before delivering
    /// any input, it releases this batch's retained events before replying.
    /// Rust then issues `DiscardInputs` for inputs still in its queue.
    DeliverInputs {
        session_id: FieldSessionId,
        operation_id: OperationId,
        input_ids: Vec<InputId>,
    },
    HistoryStep {
        session_id: FieldSessionId,
        operation_id: OperationId,
        direction: HistoryDirection,
    },
    ReadClipboard {
        session_id: FieldSessionId,
        operation_id: OperationId,
    },
    WriteClipboard {
        session_id: FieldSessionId,
        operation_id: OperationId,
        text: Vec<u16>,
    },
}

pub enum FieldSnapshotFailure {
    /// Original field can no longer be used
    TargetUnavailable,

    /// Adapter could not obtain usable text and selection
    AcquisitionFailed,
}

pub struct FieldSnapshotReply<'text> {
    pub session_id: FieldSessionId,
    pub operation_id: OperationId,
    pub result: Result<FieldSnapshot<'text>, FieldSnapshotFailure>,
}

/// Readback after the adapter has finished its deletion attempt.
pub struct DeletionReply<'text> {
    pub session_id: FieldSessionId,
    pub operation_id: OperationId,
    pub readback: Result<FieldSnapshot<'text>, FieldSnapshotFailure>,
}

/// Observed text and selection after the adapter's replacement attempt.
pub struct ReplacementReply<'text> {
    pub session_id: FieldSessionId,
    pub operation_id: OperationId,
    pub readback: Result<FieldSnapshot<'text>, FieldSnapshotFailure>,
}

pub struct HistoryStepReply<'text> {
    pub session_id: FieldSessionId,
    pub operation_id: OperationId,
    /// Dispatch can succeed even when the host has no more history.
    pub posted: bool,
    pub readback: Result<FieldSnapshot<'text>, FieldSnapshotFailure>,
}

pub struct ClipboardReadReply {
    pub session_id: FieldSessionId,
    pub operation_id: OperationId,
    pub text: Option<Vec<u16>>,
}

pub struct ClipboardWriteReply {
    pub session_id: FieldSessionId,
    pub operation_id: OperationId,
    pub success: bool,
}

pub struct SelectionChangeReply<'text> {
    pub session_id: FieldSessionId,
    pub operation_id: OperationId,
    pub outcome: SelectionChangeOutcome<'text>,
}

pub enum SelectionChangeOutcome<'text> {
    /// The adapter refused the request before changing the field.
    RefusedBeforeChange,

    /// The attempt finished; Rust must inspect the readback.
    Finished {
        readback: Result<FieldSnapshot<'text>, FieldSnapshotFailure>,
    },

    /// The adapter cannot yet establish whether the attempt finished.
    Unresolved,
}

pub(crate) enum InputDeliveryOutcome {
    Delivered,
    Refused,

    /// The adapter delivered a nonempty prefix, then released the unsent
    /// remainder. At least one input was left unsent.
    Partial,

    /// The adapter cannot yet establish whether the delivery finished.
    Unresolved,
}

pub(crate) struct InputDeliveryReply {
    pub session_id: FieldSessionId,
    pub operation_id: OperationId,
    pub outcome: InputDeliveryOutcome,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldSessionFailure {
    /// The adapter refused the selection change before making any change,
    /// for example because the field became read-only or no safe
    /// selection-setting mechanism was available.
    SelectionChangeRefused,

    /// The adapter could not acquire usable field text and selection,
    /// for example because a platform read failed or returned incomplete
    /// or invalid data.
    SnapshotAcquisitionFailed,

    /// The original field is no longer usable; its session has been retired.
    FieldTargetUnavailable,

    /// The snapshot cannot safely support the requested Normal-mode motion,
    /// such as a nonempty selection or an invalid caret origin.
    InvalidPlanningContext,

    /// The attempt finished, but observed text or selection differed
    /// from the expected result, such as after an external edit.
    SelectionReadbackMismatch,

    /// The observed text or selection differs from the planned deletion.
    DeletionReadbackMismatch,

    /// The observed text or selection differs from the planned replacement.
    ReplacementReadbackMismatch,

    /// The attempt finished, but the adapter could not obtain usable
    /// readback, so Rust cannot verify the resulting text and selection.
    SelectionReadbackUnavailable,

    /// Normal-mode input used a modifier combination this slice
    /// does not interpret.
    UnsupportedModifiedInput,

    /// We queued more keys than MAX_QUEUED_INPUTS, so we return a failure here.
    QueueOverflowFailure,
}

/// Enum to describe what IME composition state we are in.
///
/// Composition can change between key strokes, so every key press is probably
/// interested in whether we have IME composition active or not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompositionState {
    /// IME composition is known to be inactive
    Inactive,

    /// IME composition is known to be active.
    Active,

    /// The adapter is not sure whether composition is active or not, because
    /// the field is not properly reporting that through standard APIs.
    Unknown,
}

/// Are we eligible to be editing right now?
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldInputFacts {
    /// Can we read the current text + selection range in this field?
    pub can_read_text_and_selection: bool,

    /// Does this field have APIs to set the selection?
    pub can_set_selection: bool,

    /// Are we in a invisible/password-protected field?
    pub is_password: bool,

    /// What is the IME composition state of this field?
    pub composition: CompositionState,

    /// Does this field support multiple lines of text?
    pub is_multiline: bool,
}

impl FieldInputFacts {
    pub fn permits_normal_entry(&self) -> bool {
        self.can_read_text_and_selection
            && self.can_set_selection
            && !self.is_password
            && self.composition != CompositionState::Active
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod visual_selection {
        use super::*;

        #[test]
        fn native_range_at_entry_includes_the_whole_grapheme() {
            let text: Vec<_> = "a👩‍💻b".encode_utf16().collect();
            let selection = VisualSelection::at(Utf16Offset(1));

            let range = selection.native_range(&text);

            assert_eq!(range, Some(1..6));
        }

        #[test]
        fn native_range_includes_both_endpoints_in_either_direction() {
            let text: Vec<_> = "ab😀cd".encode_utf16().collect();
            for (anchor, cursor) in [(1, 2), (2, 1)] {
                let selection = VisualSelection {
                    anchor: Utf16Offset(anchor),
                    cursor: Utf16Offset(cursor),
                };

                let range = selection.native_range(&text);

                assert_eq!(range, Some(1..4));
            }
        }
    }

    mod field_input_facts {
        use super::*;

        mod permits_normal_entry {
            use super::*;

            #[test]
            fn unknown_composition_allows_otherwise_supported_entry() {
                let facts = FieldInputFacts {
                    can_read_text_and_selection: true,
                    can_set_selection: true,
                    is_password: false,
                    composition: CompositionState::Unknown,
                    is_multiline: true,
                };

                assert!(facts.permits_normal_entry());
            }

            #[test]
            fn active_composition_blocks_normal_entry() {
                let facts = FieldInputFacts {
                    can_read_text_and_selection: true,
                    can_set_selection: true,
                    is_password: false,
                    composition: CompositionState::Active,
                    is_multiline: true,
                };

                assert!(!facts.permits_normal_entry());
            }

            #[test]
            fn unsupported_field_facts_block_normal_entry() {
                let supported = FieldInputFacts {
                    can_read_text_and_selection: true,
                    can_set_selection: true,
                    is_password: false,
                    composition: CompositionState::Inactive,
                    is_multiline: true,
                };

                assert!(supported.permits_normal_entry());

                for blocked in [
                    FieldInputFacts {
                        can_read_text_and_selection: false,
                        ..supported
                    },
                    FieldInputFacts {
                        can_set_selection: false,
                        ..supported
                    },
                    FieldInputFacts {
                        is_password: true,
                        ..supported
                    },
                ] {
                    assert!(!blocked.permits_normal_entry());
                }
            }
        }
    }
}
