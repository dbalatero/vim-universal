//! Platform-neutral inputs, outputs, and identities for field sessions.

use crate::{field_snapshot::FieldSnapshot, key::Key, motion::Utf16Offset};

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
    #[cfg_attr(
        test,
        expect(
            dead_code,
            reason = "Deferred input handling follows in VIM-38"
        )
    )]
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
}

/// Defines work that the platform adapter needs to do on behalf of a field session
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

    /// The attempt finished, but the adapter could not obtain usable
    /// readback, so Rust cannot verify the resulting text and caret.
    CaretReadbackUnavailable,

    /// Normal-mode input used a modifier combination this slice
    /// does not interpret.
    UnsupportedModifiedInput,

    /// Input arrived while platform work was outstanding.
    /// No input was retained; the existing operation remains pending.
    SessionBusy,
}
