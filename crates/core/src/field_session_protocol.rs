//! Platform-neutral inputs, outputs, and identities for field sessions.

use crate::{
    field_snapshot::FieldSnapshot, key::Key, motion::Utf16Offset,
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
    SetCaret {
        session_id: FieldSessionId,
        operation_id: OperationId,
        position: Utf16Offset,
    },
    /// Delete `length` UTF-16 code units beginning at `start`.
    DeleteRange {
        session_id: FieldSessionId,
        operation_id: OperationId,
        start: Utf16Offset,
        length: u64,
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Modifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub meta: bool,
}

impl Modifiers {
    pub fn has_non_shift_modifiers(&self) -> bool {
        self.control || self.alt || self.meta
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyInput {
    pub key: Key,
    pub modifiers: Modifiers,
}

impl KeyInput {
    pub fn for_char(character: char) -> Self {
        Self {
            key: Key::Character(character),
            modifiers: Modifiers::default(),
        }
    }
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

pub struct HistoryStepReply<'text> {
    pub session_id: FieldSessionId,
    pub operation_id: OperationId,
    /// Dispatch can succeed even when the host has no more history.
    pub posted: bool,
    pub readback: Result<FieldSnapshot<'text>, FieldSnapshotFailure>,
}

pub struct CaretChangeReply<'text> {
    pub session_id: FieldSessionId,
    pub operation_id: OperationId,
    pub outcome: CaretChangeOutcome<'text>,
}

pub enum CaretChangeOutcome<'text> {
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
    /// The adapter refused the caret change before making any change,
    /// for example because the field became read-only or no safe
    /// selection-setting mechanism was available.
    CaretChangeRefused,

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
    CaretReadbackMismatch,

    /// The observed text or selection differs from the planned deletion.
    DeletionReadbackMismatch,

    /// The attempt finished, but the adapter could not obtain usable
    /// readback, so Rust cannot verify the resulting text and caret.
    CaretReadbackUnavailable,

    /// Normal-mode input used a modifier combination this slice
    /// does not interpret.
    UnsupportedModifiedInput,

    /// Input arrived while platform work was outstanding.
    /// No input was retained; the existing operation remains pending.
    SessionBusy,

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
