mod session_registry;

use crate::{
    ffi::session_registry::{SessionRegistryError, session_registry},
    field_session::protocol::{
        ClipboardReadReply, ClipboardWriteReply, CompositionState,
        DeletionReply, FieldInputFacts, FieldSessionFailure, FieldSessionId,
        FieldSessionUpdate, FieldSnapshotFailure, FieldSnapshotReply,
        HistoryDirection, HistoryStepReply, InputDeliveryOutcome,
        InputDeliveryReply, InputId, KeyHandlingDecision, KeyResponse,
        OperationId, PlatformRequest, ReplacementReply, SelectionChangeOutcome,
        SelectionChangeReply,
    },
    field_snapshot::FieldSnapshot,
    grapheme::ValidatedUtf16,
    user_facing_notice::{
        UserFacingError, UserFacingNotice, UserFacingWarning,
    },
};

const MAX_UTF16_UNITS: usize = isize::MAX as usize / size_of::<u16>();

const VU_STATUS_OK: u32 = 0;
const VU_STATUS_INVALID_SNAPSHOT: u32 = 1;
const VU_STATUS_INVALID_HANDLE: u32 = 2;
const VU_STATUS_HANDLE_EXHAUSTED: u32 = 3;
const VU_STATUS_INTERNAL_ERROR: u32 = 4;
const VU_STATUS_INVALID_KEY_INPUT: u32 = 6;
const VU_STATUS_INVALID_FIELD_INPUT_FACTS: u32 = 7;
const VU_STATUS_INVALID_SNAPSHOT_REPLY: u32 = 8;
const VU_STATUS_INVALID_SELECTION_CHANGE_REPLY: u32 = 9;
const VU_STATUS_INVALID_INPUT_DELIVERY_REPLY: u32 = 10;
const VU_STATUS_INVALID_HISTORY_STEP_REPLY: u32 = 11;
const VU_STATUS_INVALID_CLIPBOARD_WRITE_REPLY: u32 = 12;
const VU_STATUS_INVALID_CLIPBOARD_READ_REPLY: u32 = 13;

fn session_registry_error_status(error: SessionRegistryError) -> u32 {
    match error {
        SessionRegistryError::InvalidHandle => VU_STATUS_INVALID_HANDLE,
        SessionRegistryError::HandleExhausted => VU_STATUS_HANDLE_EXHAUSTED,
        SessionRegistryError::LockPoisoned => VU_STATUS_INTERNAL_ERROR,
    }
}

#[repr(C)]
struct VUSelection {
    // Offset where the selection begins, in UTF-16 code units
    start: u64,

    // Number of selected UTF-16 code units. Zero means no selection, just a
    // blinking caret
    length: u64,
}

#[repr(C)]
pub struct VUFieldSnapshot {
    // UTF-16 text owned by the caller. Rust borrows it only during
    // this call. May be NULL only when text_len is zero.
    text: *const u16,

    // Number of readable uint16_t units at text.
    // No null terminator is required or counted.
    text_len: usize,

    // Current selection within text, measured from its beginning.
    selection: VUSelection,
}

impl VUFieldSnapshot {
    /// Validates the selection and borrows the caller's UTF-16 text.
    ///
    /// # Safety
    ///
    /// For a non-null pointer and a nonzero length within the slice size
    /// limit, the pointer must be aligned and readable for `text_len`
    /// initialized UTF-16 units in one allocation. Keep that storage alive
    /// and unchanged for the lifetime of the returned snapshot.
    unsafe fn decode(&self) -> Result<FieldSnapshot<'_>, u32> {
        let missing_text_pointer = self.text.is_null() && self.text_len != 0;

        // Rust slices cannot occupy more than isize::MAX bytes, so we calculate that
        // based off the size of UTF-16 units (u16)
        let text_too_large = self.text_len > MAX_UTF16_UNITS;

        if missing_text_pointer || text_too_large {
            return Err(VU_STATUS_INVALID_SNAPSHOT);
        }

        let text: &[u16] = if self.text_len == 0 {
            &[]
        } else {
            // SAFETY: Null and size checks passed. The caller guarantees
            // alignment, initialization, and validity for the returned borrow.
            unsafe { std::slice::from_raw_parts(self.text, self.text_len) }
        };

        FieldSnapshot::new(text, self.selection.start, self.selection.length)
            .map_err(|_| VU_STATUS_INVALID_SNAPSHOT)
    }

    /// Only AVAILABLE reads the text buffer.
    ///
    /// # Safety
    ///
    /// For AVAILABLE with non-null `text` and `1..=MAX_UTF16_UNITS` units,
    /// `text` must point to `text_len` initialized, readable `u16` values
    /// in one allocation, aligned for `u16`. Keep that allocation alive and
    /// its contents unchanged for as long as the returned snapshot is used.
    unsafe fn decode_outcome(
        &self,
        outcome: u32,
    ) -> Result<Result<FieldSnapshot<'_>, FieldSnapshotFailure>, u32> {
        match outcome {
            // SAFETY: The caller guarantees the buffer is valid for this borrow.
            VU_SNAPSHOT_OUTCOME_AVAILABLE => Ok(Ok(unsafe { self.decode()? })),
            VU_SNAPSHOT_OUTCOME_ACQUISITION_FAILED => {
                Ok(Err(FieldSnapshotFailure::AcquisitionFailed))
            }
            VU_SNAPSHOT_OUTCOME_TARGET_UNAVAILABLE => {
                Ok(Err(FieldSnapshotFailure::TargetUnavailable))
            }
            _ => Err(VU_STATUS_INVALID_SNAPSHOT_REPLY),
        }
    }
}

const VU_SNAPSHOT_OUTCOME_AVAILABLE: u32 = 0;
const VU_SNAPSHOT_OUTCOME_ACQUISITION_FAILED: u32 = 1;
const VU_SNAPSHOT_OUTCOME_TARGET_UNAVAILABLE: u32 = 2;

#[repr(C)]
pub struct VUFieldSnapshotReply {
    session_id: u64,
    operation_id: u64,
    outcome: u32,
    snapshot: VUFieldSnapshot,
}

impl VUFieldSnapshotReply {
    /// Preserves the request IDs and the adapter's reported outcome.
    /// An unknown outcome returns `VU_STATUS_INVALID_SNAPSHOT_REPLY`.
    ///
    /// # Safety
    ///
    /// Only `AVAILABLE` reads the snapshot. Its buffer must satisfy
    /// [`VUFieldSnapshot::decode`]'s contract until the returned reply is
    /// consumed and the session finishes using the borrowed text.
    unsafe fn decode(&self) -> Result<FieldSnapshotReply<'_>, u32> {
        Ok(FieldSnapshotReply {
            session_id: FieldSessionId(self.session_id),
            operation_id: OperationId(self.operation_id),
            // SAFETY: The caller guarantees the snapshot buffer contract.
            result: unsafe { self.snapshot.decode_outcome(self.outcome)? },
        })
    }
}

#[repr(C)]
pub struct VUDeletionReply {
    session_id: u64,
    operation_id: u64,
    readback_outcome: u32,
    readback: VUFieldSnapshot,
}

#[repr(C)]
pub struct VUReplacementReply {
    session_id: u64,
    operation_id: u64,
    readback_outcome: u32,
    readback: VUFieldSnapshot,
}

impl VUReplacementReply {
    /// # Safety
    /// An AVAILABLE readback must satisfy `VUFieldSnapshot::decode`'s
    /// buffer contract for the lifetime of the returned reply.
    unsafe fn decode(&self) -> Result<ReplacementReply<'_>, u32> {
        Ok(ReplacementReply {
            session_id: FieldSessionId(self.session_id),
            operation_id: OperationId(self.operation_id),
            // SAFETY: The caller keeps the readback valid for this borrow.
            readback: unsafe {
                self.readback.decode_outcome(self.readback_outcome)?
            },
        })
    }
}

#[repr(C)]
pub struct VUHistoryStepReply {
    session_id: u64,
    operation_id: u64,
    posted: u32,
    readback_outcome: u32,
    readback: VUFieldSnapshot,
}

#[repr(C)]
pub struct VUClipboardWriteReply {
    session_id: u64,
    operation_id: u64,
    success: u32,
}

#[repr(C)]
pub struct VUClipboardReadReply {
    session_id: u64,
    operation_id: u64,
    has_text: u32,
    text: *const u16,
    text_len: usize,
}

impl VUClipboardReadReply {
    /// # Safety
    /// For present text with a non-null pointer and 1..=MAX_UTF16_UNITS
    /// units, the caller must keep that many initialized u16s readable,
    /// aligned and unchanged in one allocation until this call returns.
    unsafe fn decode(self) -> Result<ClipboardReadReply, u32> {
        let has_text = decode_abi_bool(self.has_text)
            .map_err(|_| VU_STATUS_INVALID_CLIPBOARD_READ_REPLY)?;

        let text = if !has_text {
            None
        } else if self.text_len == 0 {
            Some(Vec::new())
        } else {
            if self.text.is_null() || self.text_len > MAX_UTF16_UNITS {
                return Err(VU_STATUS_INVALID_CLIPBOARD_READ_REPLY);
            }

            // SAFETY: The caller guarantees the checked buffer is readable
            // until we copy it for the pending put.
            let units =
                unsafe { std::slice::from_raw_parts(self.text, self.text_len) };
            ValidatedUtf16::new(units)
                .map_err(|_| VU_STATUS_INVALID_CLIPBOARD_READ_REPLY)?;
            Some(units.to_vec())
        };

        Ok(ClipboardReadReply {
            session_id: FieldSessionId(self.session_id),
            operation_id: OperationId(self.operation_id),
            text,
        })
    }
}

const VU_INPUT_DELIVERY_OUTCOME_DELIVERED: u32 = 0;
const VU_INPUT_DELIVERY_OUTCOME_REFUSED: u32 = 1;
const VU_INPUT_DELIVERY_OUTCOME_PARTIAL: u32 = 2;
const VU_INPUT_DELIVERY_OUTCOME_UNRESOLVED: u32 = 3;

#[repr(C)]
pub struct VUInputDeliveryReply {
    session_id: u64,
    operation_id: u64,
    outcome: u32,
}

impl InputDeliveryOutcome {
    pub(crate) fn from_ffi(outcome: u32) -> Result<Self, u32> {
        match outcome {
            VU_INPUT_DELIVERY_OUTCOME_DELIVERED => Ok(Self::Delivered),
            VU_INPUT_DELIVERY_OUTCOME_REFUSED => Ok(Self::Refused),
            VU_INPUT_DELIVERY_OUTCOME_PARTIAL => Ok(Self::Partial),
            VU_INPUT_DELIVERY_OUTCOME_UNRESOLVED => Ok(Self::Unresolved),
            _ => Err(VU_STATUS_INVALID_INPUT_DELIVERY_REPLY),
        }
    }
}

impl VUInputDeliveryReply {
    fn decode(self) -> Result<InputDeliveryReply, u32> {
        let outcome = InputDeliveryOutcome::from_ffi(self.outcome)?;

        Ok(InputDeliveryReply {
            outcome,
            session_id: FieldSessionId(self.session_id),
            operation_id: OperationId(self.operation_id),
        })
    }
}

const VU_SELECTION_CHANGE_OUTCOME_FINISHED: u32 = 0;
const VU_SELECTION_CHANGE_OUTCOME_UNRESOLVED: u32 = 1;
const VU_SELECTION_CHANGE_OUTCOME_REFUSED_BEFORE_CHANGE: u32 = 2;

#[repr(C)]
pub struct VUSelectionChangeReply {
    session_id: u64,
    operation_id: u64,
    outcome: u32,

    /// One of VU_SNAPSHOT_OUTCOME_* for a finished selection change.
    readback_outcome: u32,

    /// Read only for VU_SELECTION_CHANGE_OUTCOME_FINISHED with an AVAILABLE
    /// `readback_outcome`
    readback: VUFieldSnapshot,
}

impl VUSelectionChangeReply {
    /// # Safety
    /// For FINISHED with AVAILABLE readback, the caller must uphold
    /// `VUFieldSnapshot::decode`'s buffer contract for the lifetime of the
    /// returned reply.
    unsafe fn decode(&self) -> Result<SelectionChangeReply<'_>, u32> {
        match self.outcome {
            VU_SELECTION_CHANGE_OUTCOME_UNRESOLVED => {
                Ok(SelectionChangeReply {
                    session_id: FieldSessionId(self.session_id),
                    operation_id: OperationId(self.operation_id),
                    outcome: SelectionChangeOutcome::Unresolved,
                })
            }
            VU_SELECTION_CHANGE_OUTCOME_REFUSED_BEFORE_CHANGE => {
                Ok(SelectionChangeReply {
                    session_id: FieldSessionId(self.session_id),
                    operation_id: OperationId(self.operation_id),
                    outcome: SelectionChangeOutcome::RefusedBeforeChange,
                })
            }
            VU_SELECTION_CHANGE_OUTCOME_FINISHED => {
                // SAFETY: The caller guarantees the finished readback buffer contract.
                let readback = unsafe {
                    self.readback.decode_outcome(self.readback_outcome)?
                };

                Ok(SelectionChangeReply {
                    session_id: FieldSessionId(self.session_id),
                    operation_id: OperationId(self.operation_id),
                    outcome: SelectionChangeOutcome::Finished { readback },
                })
            }
            _ => Err(VU_STATUS_INVALID_SELECTION_CHANGE_REPLY),
        }
    }
}

/// Opaque registry ID. Zero is invalid; released IDs are never reused.
type VUSessionHandle = u64;

/// C-compatible creation result with a nonzero handle only on success.
/// The caller releases the session and frees `ui_state` separately. The nested
/// UI status matches `status`; copying the result does not duplicate ownership.
#[repr(C)]
pub struct VUSessionCreateResult {
    status: u32,
    handle: VUSessionHandle,
    ui_state: VUOwnedUiState,
}

/// Creates a Rust-owned session in Insert mode with empty pending input.
///
/// Returns `VU_STATUS_OK` and a nonzero handle on success. The caller must
/// coordinate one release; copying the handle does not retain the session.
/// Returns handle zero with `VU_STATUS_HANDLE_EXHAUSTED` if IDs are exhausted,
/// or `VU_STATUS_INTERNAL_ERROR` for lock poisoning or a caught unwinding panic.
/// Released IDs do not become available for reuse.
///
/// The returned `ui_state` owns an independent initial snapshot. Pass it to
/// `vu_owned_ui_state_free` on success or failure. Freeing the snapshot does not
/// release the session, and releasing the session does not free the snapshot.
/// On failure, UI mode is ignored and pending text is null with length zero.
///
/// Registry access is synchronous and mutex-serialized, with no ordering
/// guarantee between concurrent callers. This does not acquire a native field.
/// Unwinding panics are caught before crossing C; aborting failures remain fatal.
/// A panic while holding the registry lock poisons it and prevents later access.
#[unsafe(no_mangle)]
pub extern "C" fn vu_session_create() -> VUSessionCreateResult {
    let result = std::panic::catch_unwind(|| {
        session_registry()
            .create()
            .map(|created| VUSessionCreateResult {
                status: VU_STATUS_OK,
                handle: created.handle,
                ui_state: VUOwnedUiState::from_ui_state(created.ui_state),
            })
            .map_err(session_registry_error_status)
    })
    .unwrap_or(Err(VU_STATUS_INTERNAL_ERROR));

    match result {
        Ok(created) => created,
        Err(status) => VUSessionCreateResult {
            status,
            handle: 0,
            ui_state: VUOwnedUiState::for_error(status),
        },
    }
}

/// Removes a session and drops its Rust-owned state before returning success.
///
/// Returns `VU_STATUS_OK`, or `VU_STATUS_INVALID_HANDLE` for zero, unknown, or
/// already released IDs. Callers should clear their stored handle on either
/// status. Returns `VU_STATUS_INTERNAL_ERROR` for a poisoned registry lock or
/// caught unwinding panic; that status does not confirm cleanup. Poisoned state
/// is not recovered. No pointer validity precondition applies to numeric IDs.
///
/// Registry access is synchronous and mutex-serialized. Concurrent releases
/// yield one success, then invalid-handle errors, absent an internal error.
/// Callers must synchronize their own handle storage. Release cannot cancel
/// dispatched host work: adapters retain their targets/resources until safe
/// cleanup. Unwinding panics are caught before crossing C; aborts remain fatal.
/// Previously returned UI snapshots remain valid and require separate cleanup
/// with `vu_owned_ui_state_free`.
#[unsafe(no_mangle)]
pub extern "C" fn vu_session_release(handle: VUSessionHandle) -> u32 {
    let result = std::panic::catch_unwind(|| {
        session_registry()
            .release(handle)
            .map_err(session_registry_error_status)
    })
    .unwrap_or(Err(VU_STATUS_INTERNAL_ERROR));

    match result {
        Ok(()) => VU_STATUS_OK,
        Err(status) => status,
    }
}

const VU_MODE_INSERT: u32 = 0;
const VU_MODE_NORMAL: u32 = 1;
const VU_MODE_VISUAL: u32 = 2;

const VU_USER_NOTICE_TYPE_NONE: u32 = 0;
const VU_USER_NOTICE_TYPE_WARNING: u32 = 1;
const VU_USER_NOTICE_TYPE_ERROR: u32 = 2;

/// Severity and code select a localized message. Command keys borrow static
/// UTF-8 bytes, so the notice never needs a separate allocation or destructor.
#[repr(C)]
pub struct VUUserFacingNotice {
    severity: u32,
    code: u32,
    queue_limit: u32,
    command_keys: *const u8,
    command_keys_len: usize,
}

impl VUUserFacingNotice {
    const NONE: Self = Self {
        severity: VU_USER_NOTICE_TYPE_NONE,
        code: 0,
        queue_limit: 0,
        command_keys: std::ptr::null(),
        command_keys_len: 0,
    };

    fn from_notice(notice: Option<UserFacingNotice>) -> Self {
        let Some(notice) = notice else {
            return Self::NONE;
        };

        let code = notice.code();
        match notice {
            UserFacingNotice::Warning(
                UserFacingWarning::UnsupportedCommand { command },
            ) => {
                let keys: &'static str = command.keys();
                Self {
                    severity: VU_USER_NOTICE_TYPE_WARNING,
                    code,
                    command_keys: keys.as_ptr(),
                    command_keys_len: keys.len(),
                    ..Self::NONE
                }
            }
            UserFacingNotice::Error(error) => Self {
                severity: VU_USER_NOTICE_TYPE_ERROR,
                code,
                queue_limit: match error {
                    UserFacingError::SelectionReadbackMismatch => 0,
                    UserFacingError::InputQueueOverflow { limit } => limit,
                },
                ..Self::NONE
            },
        }
    }
}

/// Owned UI snapshot independent of the session's lifetime and later changes.
/// On success, mode is a `VU_MODE_*` tag and text is UTF-8 without a NUL
/// terminator; length counts bytes. Empty text uses null and length zero.
/// On failure, mode is ignored, text is null with length zero and notice is empty.
/// The caller must use `vu_owned_ui_state_free` for cleanup. Copying this value
/// does not duplicate ownership of its buffer.
#[repr(C)]
pub struct VUOwnedUiState {
    status: u32,
    mode: u32,
    pending_text: *const u8,
    pending_text_len: usize,
    notice: VUUserFacingNotice,
}

impl VUOwnedUiState {
    fn for_error(status: u32) -> Self {
        Self {
            status,
            mode: 0,
            pending_text: std::ptr::null(),
            pending_text_len: 0,
            notice: VUUserFacingNotice::NONE,
        }
    }

    fn from_ui_state(ui: crate::field_session::protocol::UiState) -> Self {
        use crate::field_session::protocol::Mode;

        let mode = match ui.mode {
            Mode::Insert => VU_MODE_INSERT,
            Mode::Normal => VU_MODE_NORMAL,
            Mode::Visual(_) => VU_MODE_VISUAL,
        };

        let bytes = ui.pending_input.into_bytes().into_boxed_slice();
        let pending_text_len = bytes.len();

        let pending_text = if bytes.is_empty() {
            std::ptr::null()
        } else {
            // This gives us a pointer without freeing the allocation when this
            // function returns.
            //
            // This allows the platform to free this pointer when it's done.
            Box::into_raw(bytes) as *const u8
        };

        Self {
            status: VU_STATUS_OK,
            mode,
            pending_text,
            pending_text_len,
            notice: VUUserFacingNotice::from_notice(ui.notice),
        }
    }
}

/// Releases the pending-text allocation in the `ui_state` returned by
/// `vu_session_create`. For key responses, free the entire update.
/// Empty/error results are safe to free. Does not release the session itself.
///
/// # Safety
///
/// `state` must be an original Rust-owned UI state. For nested states,
/// only the enclosing update destructor may transfer ownership here.
/// Return allocation ownership exactly once, even if the struct was copied.
/// Its allocation must not have been freed already, including by another copy
/// or a foreign allocator. No references to its text may be used after this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vu_owned_ui_state_free(state: VUOwnedUiState) {
    if state.pending_text.is_null() {
        return;
    }

    let slice = std::ptr::slice_from_raw_parts_mut(
        state.pending_text as *mut u8,
        state.pending_text_len,
    );

    // SAFETY: the caller supplies the original pointer + length from
    // Box::into_raw, with ownership returned exactly once.
    unsafe {
        drop(Box::from_raw(slice));
    }
}

const VU_KEY_CHARACTER: u32 = 0;
const VU_KEY_ESCAPE: u32 = 1;

const VU_MODIFIER_SHIFT: u32 = 1;
const VU_MODIFIER_CONTROL: u32 = 2;
const VU_MODIFIER_ALT: u32 = 4;
const VU_MODIFIER_META: u32 = 8;

#[repr(C)]
pub struct VUKeyInput {
    key_type: u32,
    character_code_point: u32,
    modifiers_held: u32,
}

#[repr(C)]
pub struct VUFieldInputFacts {
    pub can_read_text_and_selection: u32,
    pub can_set_selection: u32,
    pub is_password: u32,
    pub composition: u32,
    pub is_multiline: u32,
}

fn decode_abi_bool(value: u32) -> Result<bool, ()> {
    match value {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(()),
    }
}

const VU_COMPOSITION_INACTIVE: u32 = 0;
const VU_COMPOSITION_ACTIVE: u32 = 1;
const VU_COMPOSITION_UNKNOWN: u32 = 2;

impl VUFieldInputFacts {
    fn decode(self) -> Result<FieldInputFacts, u32> {
        let facts = FieldInputFacts {
            can_read_text_and_selection: decode_abi_bool(
                self.can_read_text_and_selection,
            )
            .map_err(|_| VU_STATUS_INVALID_FIELD_INPUT_FACTS)?,
            can_set_selection: decode_abi_bool(self.can_set_selection)
                .map_err(|_| VU_STATUS_INVALID_FIELD_INPUT_FACTS)?,
            is_password: decode_abi_bool(self.is_password)
                .map_err(|_| VU_STATUS_INVALID_FIELD_INPUT_FACTS)?,
            composition: match self.composition {
                VU_COMPOSITION_INACTIVE => CompositionState::Inactive,
                VU_COMPOSITION_ACTIVE => CompositionState::Active,
                VU_COMPOSITION_UNKNOWN => CompositionState::Unknown,
                _ => return Err(VU_STATUS_INVALID_FIELD_INPUT_FACTS),
            },
            is_multiline: decode_abi_bool(self.is_multiline)
                .map_err(|_| VU_STATUS_INVALID_FIELD_INPUT_FACTS)?,
        };

        Ok(facts)
    }
}

enum KeyInputDecodeError {
    UnknownKey,
    InvalidCharacterCodePoint,
    UnexpectedCharacterCodePoint,
    UnknownModifiers,
}

impl VUKeyInput {
    fn decode(&self) -> Result<crate::key::KeyInput, KeyInputDecodeError> {
        use crate::key::{KeyInput, Modifiers};

        let known_modifiers = VU_MODIFIER_SHIFT
            | VU_MODIFIER_CONTROL
            | VU_MODIFIER_ALT
            | VU_MODIFIER_META;

        if self.modifiers_held & !known_modifiers != 0 {
            return Err(KeyInputDecodeError::UnknownModifiers);
        }

        Ok(KeyInput {
            key: self.decode_key()?,
            modifiers: Modifiers {
                shift: self.modifiers_held & VU_MODIFIER_SHIFT != 0,
                control: self.modifiers_held & VU_MODIFIER_CONTROL != 0,
                alt: self.modifiers_held & VU_MODIFIER_ALT != 0,
                meta: self.modifiers_held & VU_MODIFIER_META != 0,
            },
        })
    }

    fn decode_key(&self) -> Result<crate::key::Key, KeyInputDecodeError> {
        use crate::key::Key;

        match self.key_type {
            VU_KEY_CHARACTER => char::from_u32(self.character_code_point)
                .map(Key::Character)
                .ok_or(KeyInputDecodeError::InvalidCharacterCodePoint),
            VU_KEY_ESCAPE => {
                if self.character_code_point != 0 {
                    return Err(
                        KeyInputDecodeError::UnexpectedCharacterCodePoint,
                    );
                }

                Ok(Key::Escape)
            }
            _ => Err(KeyInputDecodeError::UnknownKey),
        }
    }
}

const VU_KEY_PASS_THROUGH: u32 = 0;
const VU_KEY_CONSUME: u32 = 1;
const VU_KEY_DEFER: u32 = 2;

/// Immediate key decision and owned session update. Free the entire update
/// once with `vu_owned_session_update_free`, including on ABI errors.
#[repr(C)]
pub struct VUKeyResponse {
    status: u32,
    decision: u32,
    update: VUOwnedSessionUpdate,
}

impl VUKeyResponse {
    fn for_error(status: u32) -> Self {
        Self {
            status,
            decision: VU_KEY_PASS_THROUGH,
            update: VUOwnedSessionUpdate {
                ui_state: VUOwnedUiState::for_error(status),
                requests: std::ptr::null(),
                requests_len: 0,
                failure: VU_SESSION_FAILURE_NONE,
            },
        }
    }

    fn from_key_response(response: KeyResponse) -> Result<Self, u32> {
        let decision = match response.decision {
            KeyHandlingDecision::PassThrough => VU_KEY_PASS_THROUGH,
            KeyHandlingDecision::Consume => VU_KEY_CONSUME,
            KeyHandlingDecision::Defer => VU_KEY_DEFER,
        };

        Ok(Self {
            status: VU_STATUS_OK,
            decision,
            update: VUOwnedSessionUpdate::from_update(response.update),
        })
    }
}

#[repr(C)]
pub struct VUSessionUpdateResult {
    status: u32,
    update: VUOwnedSessionUpdate,
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vu_session_reply_to_snapshot(
    handle: VUSessionHandle,
    reply: VUFieldSnapshotReply,
) -> VUSessionUpdateResult {
    let result = std::panic::catch_unwind(|| {
        // SAFETY: For AVAILABLE, the caller keeps the UTF-16 buffer readable
        // and unchanged until this call returns
        let reply = unsafe { reply.decode()? };

        let update = session_registry()
            .with_session_and_registers(handle, |session, registers| {
                session.handle_snapshot_reply(reply, registers)
            })
            .map_err(session_registry_error_status)?;

        Ok(VUOwnedSessionUpdate::from_update(update))
    })
    .unwrap_or(Err(VU_STATUS_INTERNAL_ERROR));

    match result {
        Ok(update) => VUSessionUpdateResult {
            status: VU_STATUS_OK,
            update,
        },
        Err(status) => VUSessionUpdateResult {
            status,
            update: VUOwnedSessionUpdate::for_error(status),
        },
    }
}

/// Reports the outcome of a requested selection change. Release the returned
/// update with `vu_owned_session_update_free` on both success and error.
///
/// # Safety
///
/// Only `FINISHED` with an `AVAILABLE` readback borrows text. For a non-null
/// pointer and a nonzero length within the slice size limit, the caller must
/// provide aligned storage for `readback.text_len` initialized UTF-16 code
/// units in one allocation. Keep it readable and unchanged until this call
/// returns. All other outcomes skip the text buffer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vu_session_reply_to_selection_change(
    handle: VUSessionHandle,
    reply: VUSelectionChangeReply,
) -> VUSessionUpdateResult {
    let result = std::panic::catch_unwind(|| {
        // SAFETY: The caller guarantees the readback buffer remains valid
        // while the session handles this decoded reply below.
        let reply = unsafe { reply.decode()? };

        let update = session_registry()
            .with_session(handle, |session| {
                session.handle_selection_change_reply(reply)
            })
            .map_err(session_registry_error_status)?;

        Ok(VUOwnedSessionUpdate::from_update(update))
    })
    .unwrap_or(Err(VU_STATUS_INTERNAL_ERROR));

    match result {
        Ok(update) => VUSessionUpdateResult {
            status: VU_STATUS_OK,
            update,
        },
        Err(status) => VUSessionUpdateResult {
            status,
            update: VUOwnedSessionUpdate::for_error(status),
        },
    }
}

/// Reports the original field's readback after a deletion attempt finishes.
///
/// # Safety
///
/// For AVAILABLE, the caller must uphold the UTF-16 buffer contract of
/// `VUFieldSnapshot::decode` until this call returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vu_session_reply_to_deletion(
    handle: VUSessionHandle,
    reply: VUDeletionReply,
) -> VUSessionUpdateResult {
    let result = std::panic::catch_unwind(|| {
        // SAFETY: The caller keeps the readback valid until the call returns.
        let readback =
            unsafe { reply.readback.decode_outcome(reply.readback_outcome)? };
        let reply = DeletionReply {
            session_id: FieldSessionId(reply.session_id),
            operation_id: OperationId(reply.operation_id),
            readback,
        };

        let update = session_registry()
            .with_session_and_registers(handle, |session, registers| {
                session.handle_deletion_reply(reply, registers)
            })
            .map_err(session_registry_error_status)?;
        Ok(VUOwnedSessionUpdate::from_update(update))
    })
    .unwrap_or(Err(VU_STATUS_INTERNAL_ERROR));

    match result {
        Ok(update) => VUSessionUpdateResult {
            status: VU_STATUS_OK,
            update,
        },
        Err(status) => VUSessionUpdateResult {
            status,
            update: VUOwnedSessionUpdate::for_error(status),
        },
    }
}

/// Reports the observed text and selection after a replacement attempt.
///
/// # Safety
/// For AVAILABLE, the caller must uphold the UTF-16 buffer contract of
/// `VUFieldSnapshot::decode` until this call returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vu_session_reply_to_replacement(
    handle: VUSessionHandle,
    reply: VUReplacementReply,
) -> VUSessionUpdateResult {
    let result = std::panic::catch_unwind(|| {
        // SAFETY: The session finishes using the borrowed text in this call.
        let reply = unsafe { reply.decode()? };
        let update = session_registry()
            .with_session_and_registers(handle, |session, registers| {
                session.handle_replacement_reply(reply, registers)
            })
            .map_err(session_registry_error_status)?;

        Ok(VUOwnedSessionUpdate::from_update(update))
    })
    .unwrap_or(Err(VU_STATUS_INTERNAL_ERROR));

    match result {
        Ok(update) => VUSessionUpdateResult {
            status: VU_STATUS_OK,
            update,
        },
        Err(status) => VUSessionUpdateResult {
            status,
            update: VUOwnedSessionUpdate::for_error(status),
        },
    }
}

/// Reports dispatch and the observed field state for a history step.
///
/// # Safety
///
/// For AVAILABLE, the caller must uphold the UTF-16 buffer contract of
/// `VUFieldSnapshot::decode` until this call returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vu_session_reply_to_history_step(
    handle: VUSessionHandle,
    reply: VUHistoryStepReply,
) -> VUSessionUpdateResult {
    let result = std::panic::catch_unwind(|| {
        let posted = decode_abi_bool(reply.posted)
            .map_err(|_| VU_STATUS_INVALID_HISTORY_STEP_REPLY)?;
        // SAFETY: The caller keeps the readback valid until the call returns.
        let readback =
            unsafe { reply.readback.decode_outcome(reply.readback_outcome)? };
        let reply = HistoryStepReply {
            session_id: FieldSessionId(reply.session_id),
            operation_id: OperationId(reply.operation_id),
            posted,
            readback,
        };

        let update = session_registry()
            .with_session(handle, |session| {
                session.handle_history_step_reply(reply)
            })
            .map_err(session_registry_error_status)?;
        Ok(VUOwnedSessionUpdate::from_update(update))
    })
    .unwrap_or(Err(VU_STATUS_INTERNAL_ERROR));

    match result {
        Ok(update) => VUSessionUpdateResult {
            status: VU_STATUS_OK,
            update,
        },
        Err(status) => VUSessionUpdateResult {
            status,
            update: VUOwnedSessionUpdate::for_error(status),
        },
    }
}

/// # Safety
/// A reply with text must satisfy `VUClipboardReadReply::decode`'s buffer
/// contract for the duration of this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vu_session_reply_to_clipboard_read(
    handle: VUSessionHandle,
    reply: VUClipboardReadReply,
) -> VUSessionUpdateResult {
    let result = std::panic::catch_unwind(|| {
        // SAFETY: The caller keeps the UTF-16 buffer valid during decoding.
        let reply = unsafe { reply.decode()? };

        let update = session_registry()
            .with_session_and_registers(handle, |session, registers| {
                session.handle_clipboard_read_reply(reply, registers)
            })
            .map_err(session_registry_error_status)?;

        Ok(VUOwnedSessionUpdate::from_update(update))
    })
    .unwrap_or(Err(VU_STATUS_INTERNAL_ERROR));

    match result {
        Ok(update) => VUSessionUpdateResult {
            status: VU_STATUS_OK,
            update,
        },
        Err(status) => VUSessionUpdateResult {
            status,
            update: VUOwnedSessionUpdate::for_error(status),
        },
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn vu_session_reply_to_clipboard_write(
    handle: VUSessionHandle,
    reply: VUClipboardWriteReply,
) -> VUSessionUpdateResult {
    let result = std::panic::catch_unwind(|| {
        let reply = ClipboardWriteReply {
            session_id: FieldSessionId(reply.session_id),
            operation_id: OperationId(reply.operation_id),
            success: decode_abi_bool(reply.success)
                .map_err(|_| VU_STATUS_INVALID_CLIPBOARD_WRITE_REPLY)?,
        };

        let update = session_registry()
            .with_session(handle, |session| {
                session.handle_clipboard_write_reply(reply)
            })
            .map_err(session_registry_error_status)?;

        Ok(VUOwnedSessionUpdate::from_update(update))
    })
    .unwrap_or(Err(VU_STATUS_INTERNAL_ERROR));

    match result {
        Ok(update) => VUSessionUpdateResult {
            status: VU_STATUS_OK,
            update,
        },
        Err(status) => VUSessionUpdateResult {
            status,
            update: VUOwnedSessionUpdate::for_error(status),
        },
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn vu_session_reply_to_input_delivery(
    handle: VUSessionHandle,
    reply: VUInputDeliveryReply,
) -> VUSessionUpdateResult {
    let result = std::panic::catch_unwind(|| {
        let reply = reply.decode()?;

        let update = session_registry()
            .with_session(handle, |session| {
                session.handle_input_delivery_reply(reply)
            })
            .map_err(session_registry_error_status)?;

        Ok(VUOwnedSessionUpdate::from_update(update))
    })
    .unwrap_or(Err(VU_STATUS_INTERNAL_ERROR));

    match result {
        Ok(update) => VUSessionUpdateResult {
            status: VU_STATUS_OK,
            update,
        },
        Err(status) => VUSessionUpdateResult {
            status,
            update: VUOwnedSessionUpdate::for_error(status),
        },
    }
}

/// Submits a neutral key to the session and returns its decision and owned session update.
///
/// The caller assigns an input ID unique within the session, including failed
/// submissions. This slice does not validate uniqueness or retain native events.
/// Free the returned update with `vu_owned_session_update_free` on every result.
/// Ignore the decision and mode on non-OK status.
///
/// Malformed keys return `VU_STATUS_INVALID_KEY_INPUT` before registry access.
/// Malformed field facts return `VU_STATUS_INVALID_FIELD_INPUT_FACTS`.
/// Zero, unknown, or released handles return `VU_STATUS_INVALID_HANDLE`.
/// Lock poisoning or a caught unwinding panic returns `VU_STATUS_INTERNAL_ERROR`,
/// which does not guarantee unchanged session state. Aborting failures are fatal.
/// Registry access is mutex-serialized; callers must serialize event ordering
/// because concurrent calls have no guaranteed order.
///
/// On success the update carries UI state, ordered requests, and any session failure.
#[unsafe(no_mangle)]
pub extern "C" fn vu_session_submit_key(
    handle: VUSessionHandle,
    input_id: u64,
    input: VUKeyInput,
    facts: VUFieldInputFacts,
) -> VUKeyResponse {
    let result = std::panic::catch_unwind(|| {
        let decoded =
            input.decode().map_err(|_| VU_STATUS_INVALID_KEY_INPUT)?;

        let facts = facts.decode()?;

        let response = session_registry()
            .with_session(handle, |session| {
                session.handle_input_key(InputId(input_id), decoded, facts)
            })
            .map_err(session_registry_error_status)?;

        VUKeyResponse::from_key_response(response)
    })
    .unwrap_or(Err(VU_STATUS_INTERNAL_ERROR));

    match result {
        Ok(response) => response,
        Err(status) => VUKeyResponse::for_error(status),
    }
}

const VU_SESSION_FAILURE_NONE: u32 = 0;
const VU_SESSION_FAILURE_SELECTION_CHANGE_REFUSED: u32 = 1;
const VU_SESSION_FAILURE_SNAPSHOT_ACQUISITION_FAILED: u32 = 2;
const VU_SESSION_FAILURE_FIELD_TARGET_UNAVAILABLE: u32 = 3;
const VU_SESSION_FAILURE_INVALID_PLANNING_CONTEXT: u32 = 4;
const VU_SESSION_FAILURE_SELECTION_READBACK_MISMATCH: u32 = 5;
const VU_SESSION_FAILURE_SELECTION_READBACK_UNAVAILABLE: u32 = 6;
const VU_SESSION_FAILURE_UNSUPPORTED_MODIFIED_INPUT: u32 = 7;
// Code 8 is reserved for the former SessionBusy failure.
const VU_SESSION_FAILURE_QUEUE_OVERFLOW_FAILURE: u32 = 9;
const VU_SESSION_FAILURE_DELETION_READBACK_MISMATCH: u32 = 10;
const VU_SESSION_FAILURE_REPLACEMENT_READBACK_MISMATCH: u32 = 11;

impl FieldSessionFailure {
    fn ffi_code(self) -> u32 {
        match self {
            Self::SelectionChangeRefused => {
                VU_SESSION_FAILURE_SELECTION_CHANGE_REFUSED
            }
            Self::SnapshotAcquisitionFailed => {
                VU_SESSION_FAILURE_SNAPSHOT_ACQUISITION_FAILED
            }
            Self::FieldTargetUnavailable => {
                VU_SESSION_FAILURE_FIELD_TARGET_UNAVAILABLE
            }
            Self::InvalidPlanningContext => {
                VU_SESSION_FAILURE_INVALID_PLANNING_CONTEXT
            }
            Self::DeletionReadbackMismatch => {
                VU_SESSION_FAILURE_DELETION_READBACK_MISMATCH
            }
            Self::ReplacementReadbackMismatch => {
                VU_SESSION_FAILURE_REPLACEMENT_READBACK_MISMATCH
            }
            Self::SelectionReadbackMismatch => {
                VU_SESSION_FAILURE_SELECTION_READBACK_MISMATCH
            }
            Self::SelectionReadbackUnavailable => {
                VU_SESSION_FAILURE_SELECTION_READBACK_UNAVAILABLE
            }
            Self::UnsupportedModifiedInput => {
                VU_SESSION_FAILURE_UNSUPPORTED_MODIFIED_INPUT
            }
            Self::QueueOverflowFailure => {
                VU_SESSION_FAILURE_QUEUE_OVERFLOW_FAILURE
            }
        }
    }
}

const VU_REQUEST_READ_FIELD_SNAPSHOT: u32 = 0;
const VU_REQUEST_SET_SELECTION: u32 = 1;
const VU_REQUEST_DISCARD_INPUTS: u32 = 2;
const VU_REQUEST_DELIVER_INPUTS: u32 = 3;
const VU_REQUEST_DELETE_RANGE: u32 = 4;
const VU_REQUEST_HISTORY_STEP: u32 = 5;
const VU_REQUEST_REPLACE_RANGE: u32 = 6;
const VU_REQUEST_HIGHLIGHT_RANGE: u32 = 7;
const VU_REQUEST_WRITE_CLIPBOARD: u32 = 8;
const VU_REQUEST_READ_CLIPBOARD: u32 = 9;

const VU_HISTORY_DIRECTION_UNDO: u32 = 1;
const VU_HISTORY_DIRECTION_REDO: u32 = 2;

// Unused payload fields are zero or null for every request type.
#[derive(Default)]
#[repr(C)]
pub struct VUPlatformRequest {
    pub request_type: u32,
    pub history_direction: u32,
    pub session_id: u64,

    // Unused for DISCARD_INPUTS and HIGHLIGHT_RANGE.
    pub operation_id: u64,

    // Used for DISCARD_INPUTS, DELIVER_INPUTS
    pub input_ids: *const u64,
    pub input_ids_len: usize,

    // Original UTF-16 range for selection, edit and highlight requests.
    pub range_start: u64,
    pub range_length: u64,

    // REPLACE_RANGE and WRITE_CLIPBOARD. Owned by the enclosing update.
    pub text: *const u16,
    pub text_len: usize,
}

fn to_ffi_text(text: Vec<u16>) -> (*const u16, usize) {
    if text.is_empty() {
        return (std::ptr::null(), 0);
    }

    let len = text.len();
    (Box::into_raw(text.into_boxed_slice()) as *const u16, len)
}

fn to_ffi_input_ids(input_ids: Vec<InputId>) -> (usize, *const u64) {
    let ids = input_ids
        .into_iter()
        .map(|id| id.0)
        .collect::<Vec<u64>>()
        .into_boxed_slice();

    let input_ids_len = ids.len();
    let input_ids = if ids.is_empty() {
        std::ptr::null()
    } else {
        Box::into_raw(ids) as *const u64
    };

    (input_ids_len, input_ids)
}

impl VUPlatformRequest {
    fn from_request(request: PlatformRequest) -> Self {
        match request {
            PlatformRequest::ReadFieldSnapshot {
                session_id,
                operation_id,
            } => VUPlatformRequest {
                request_type: VU_REQUEST_READ_FIELD_SNAPSHOT,
                session_id: session_id.0,
                operation_id: operation_id.0,
                ..Self::default()
            },
            PlatformRequest::HighlightRange {
                session_id,
                start,
                length,
            } => VUPlatformRequest {
                request_type: VU_REQUEST_HIGHLIGHT_RANGE,
                session_id: session_id.0,
                range_start: start.0,
                range_length: length,
                ..Self::default()
            },
            PlatformRequest::SetSelection {
                session_id,
                operation_id,
                start,
                length,
            } => VUPlatformRequest {
                request_type: VU_REQUEST_SET_SELECTION,
                session_id: session_id.0,
                operation_id: operation_id.0,
                range_start: start.0,
                range_length: length,
                ..Self::default()
            },
            PlatformRequest::DeleteRange {
                session_id,
                operation_id,
                start,
                length,
            } => VUPlatformRequest {
                request_type: VU_REQUEST_DELETE_RANGE,
                session_id: session_id.0,
                operation_id: operation_id.0,
                range_start: start.0,
                range_length: length,
                ..Self::default()
            },
            PlatformRequest::ReplaceRange {
                session_id,
                operation_id,
                start,
                length,
                replacement,
            } => {
                let (text, text_len) = to_ffi_text(replacement);

                VUPlatformRequest {
                    request_type: VU_REQUEST_REPLACE_RANGE,
                    session_id: session_id.0,
                    operation_id: operation_id.0,
                    range_start: start.0,
                    range_length: length,
                    text,
                    text_len,
                    ..Self::default()
                }
            }
            PlatformRequest::DiscardInputs {
                session_id,
                input_ids,
            } => {
                let (input_ids_len, input_ids) = to_ffi_input_ids(input_ids);

                VUPlatformRequest {
                    request_type: VU_REQUEST_DISCARD_INPUTS,
                    session_id: session_id.0,
                    input_ids,
                    input_ids_len,
                    ..Self::default()
                }
            }
            PlatformRequest::DeliverInputs {
                session_id,
                operation_id,
                input_ids,
            } => {
                let (input_ids_len, input_ids) = to_ffi_input_ids(input_ids);

                VUPlatformRequest {
                    request_type: VU_REQUEST_DELIVER_INPUTS,
                    session_id: session_id.0,
                    operation_id: operation_id.0,
                    input_ids,
                    input_ids_len,
                    ..Self::default()
                }
            }
            PlatformRequest::HistoryStep {
                session_id,
                operation_id,
                direction,
            } => VUPlatformRequest {
                request_type: VU_REQUEST_HISTORY_STEP,
                session_id: session_id.0,
                operation_id: operation_id.0,
                history_direction: match direction {
                    HistoryDirection::Undo => VU_HISTORY_DIRECTION_UNDO,
                    HistoryDirection::Redo => VU_HISTORY_DIRECTION_REDO,
                },
                ..Self::default()
            },
            PlatformRequest::ReadClipboard {
                session_id,
                operation_id,
            } => VUPlatformRequest {
                request_type: VU_REQUEST_READ_CLIPBOARD,
                session_id: session_id.0,
                operation_id: operation_id.0,
                ..Self::default()
            },
            PlatformRequest::WriteClipboard {
                session_id,
                operation_id,
                text,
            } => {
                let (text, text_len) = to_ffi_text(text);

                VUPlatformRequest {
                    request_type: VU_REQUEST_WRITE_CLIPBOARD,
                    session_id: session_id.0,
                    operation_id: operation_id.0,
                    text,
                    text_len,
                    ..Self::default()
                }
            }
        }
    }
}

#[repr(C)]
pub struct VUOwnedSessionUpdate {
    pub ui_state: VUOwnedUiState,
    pub requests: *const VUPlatformRequest,
    pub requests_len: usize,
    pub failure: u32,
}

impl VUOwnedSessionUpdate {
    fn for_error(status: u32) -> Self {
        Self {
            ui_state: VUOwnedUiState::for_error(status),
            requests: std::ptr::null(),
            requests_len: 0,
            failure: VU_SESSION_FAILURE_NONE,
        }
    }

    fn from_update(update: FieldSessionUpdate) -> Self {
        // A boxed slice has exactly its length, no separate capacity to
        // preserve across C.
        let requests = update
            .requests
            .into_iter()
            .map(VUPlatformRequest::from_request)
            .collect::<Vec<_>>()
            .into_boxed_slice();

        let requests_len = requests.len();
        let requests = if requests.is_empty() {
            std::ptr::null()
        } else {
            Box::into_raw(requests) as *const VUPlatformRequest
        };

        Self {
            ui_state: VUOwnedUiState::from_ui_state(update.ui_state),
            requests,
            requests_len,
            failure: update
                .failure
                .map_or(VU_SESSION_FAILURE_NONE, FieldSessionFailure::ffi_code),
        }
    }
}

/// Releases the UI text, platform requests and their nested buffers.
/// Copy any data you need to keep before calling this function.
///
/// # Safety
///
/// Pass a Rust-returned update exactly once, with its original pointers and
/// lengths. Copies of the struct share the same allocations. Finish all reads
/// before freeing the update, and never free its nested UI state separately.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vu_owned_session_update_free(
    update: VUOwnedSessionUpdate,
) {
    // SAFETY: The caller transfers the original, still-owned UI state.
    unsafe { vu_owned_ui_state_free(update.ui_state) };

    if !update.requests.is_null() {
        let requests = std::ptr::slice_from_raw_parts_mut(
            update.requests as *mut VUPlatformRequest,
            update.requests_len,
        );

        // SAFETY: from_update transferred a boxed slice with this pointer
        // and element count.
        let requests = unsafe { Box::from_raw(requests) };

        for request in requests.iter() {
            if !request.text.is_null() {
                let text = std::ptr::slice_from_raw_parts_mut(
                    request.text as *mut u16,
                    request.text_len,
                );

                // SAFETY: from_request transferred a boxed UTF-16 slice
                // with this pointer and length to the owning update.
                unsafe { drop(Box::from_raw(text)) }
            }

            if !request.input_ids.is_null() {
                let ids = std::ptr::slice_from_raw_parts_mut(
                    request.input_ids as *mut u64,
                    request.input_ids_len,
                );

                // SAFETY: from_request transferred this boxed ID slice to the
                // update struct.
                unsafe { drop(Box::from_raw(ids)) }
            }
        }

        // This would automatically happen at the end, but explicitly dropping
        // here just to make it clear, since we're doing other manual memory
        // stuff in this function above.
        drop(requests);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlight_exports_only_the_session_and_utf16_range() {
        let request = PlatformRequest::HighlightRange {
            session_id: FieldSessionId(7),
            start: crate::grapheme::Utf16Offset(3),
            length: 5,
        };

        let raw = VUPlatformRequest::from_request(request);

        assert_eq!(raw.request_type, VU_REQUEST_HIGHLIGHT_RANGE);
        assert_eq!(raw.session_id, 7);
        assert_eq!(raw.range_start, 3);
        assert_eq!(raw.range_length, 5);
        assert_eq!(raw.operation_id, 0);
        assert!(raw.text.is_null());
        assert_eq!(raw.text_len, 0);
    }

    #[test]
    fn set_selection_exports_the_utf16_range_and_request_ids() {
        let request = PlatformRequest::SetSelection {
            session_id: FieldSessionId(7),
            operation_id: OperationId(8),
            start: crate::grapheme::Utf16Offset(3),
            length: 5,
        };

        let raw = VUPlatformRequest::from_request(request);

        assert_eq!(raw.request_type, VU_REQUEST_SET_SELECTION);
        assert_eq!(raw.session_id, 7);
        assert_eq!(raw.operation_id, 8);
        assert_eq!(raw.range_start, 3);
        assert_eq!(raw.range_length, 5);
        assert!(raw.text.is_null());
        assert_eq!(raw.text_len, 0);
    }

    #[test]
    fn replace_range_owns_utf16_independently_of_the_original_range() {
        use crate::field_session::protocol::{Mode, UiState};
        use crate::grapheme::Utf16Offset;

        for (length, text) in [(3, "😀\0e\u{301}\r\n"), (0, "abc"), (2, "")] {
            let expected: Vec<u16> = text.encode_utf16().collect();
            let update = FieldSessionUpdate {
                ui_state: UiState {
                    mode: Mode::Normal,
                    pending_input: String::new(),
                    notice: None,
                },
                requests: vec![PlatformRequest::ReplaceRange {
                    session_id: FieldSessionId(7),
                    operation_id: OperationId(8),
                    start: Utf16Offset(4),
                    length,
                    replacement: expected.clone(),
                }],
                failure: None,
            };

            let raw = VUOwnedSessionUpdate::from_update(update);

            assert_eq!(raw.requests_len, 1);
            assert!(!raw.requests.is_null());
            // SAFETY: The live update owns this one-element request array.
            let request = unsafe { &*raw.requests };
            assert_eq!(request.request_type, VU_REQUEST_REPLACE_RANGE);
            assert_eq!(request.session_id, 7);
            assert_eq!(request.operation_id, 8);
            assert_eq!(request.range_start, 4);
            assert_eq!(request.range_length, length);
            assert_eq!(request.text_len, expected.len());
            assert!(request.input_ids.is_null());

            if expected.is_empty() {
                assert!(request.text.is_null());
            } else {
                assert!(!request.text.is_null());
                // SAFETY: The update owns these units until it is freed below.
                let units = unsafe {
                    std::slice::from_raw_parts(request.text, request.text_len)
                };
                assert_eq!(units, expected.as_slice());
            }

            // SAFETY: All reads are finished. Free the original update once.
            unsafe { vu_owned_session_update_free(raw) };
        }
    }

    #[test]
    fn clipboard_write_exports_owned_utf16_including_empty_text() {
        use crate::field_session::protocol::{Mode, UiState};

        for text in ["", "\n", "e\u{301}\0\u{1F600}\r\n"] {
            let expected: Vec<u16> = text.encode_utf16().collect();
            let update = FieldSessionUpdate {
                ui_state: UiState {
                    mode: Mode::Normal,
                    pending_input: String::new(),
                    notice: None,
                },
                requests: vec![PlatformRequest::WriteClipboard {
                    session_id: FieldSessionId(4),
                    operation_id: OperationId(5),
                    text: expected.clone(),
                }],
                failure: None,
            };

            let raw = VUOwnedSessionUpdate::from_update(update);

            assert_eq!(raw.requests_len, 1);
            // SAFETY: The live update owns one request.
            let request = unsafe { &*raw.requests };
            assert_eq!(request.request_type, VU_REQUEST_WRITE_CLIPBOARD);
            assert_eq!(request.session_id, 4);
            assert_eq!(request.operation_id, 5);
            assert_eq!((request.range_start, request.range_length), (0, 0));
            assert_eq!(request.text_len, expected.len());
            assert_eq!(request.text.is_null(), expected.is_empty());
            if !expected.is_empty() {
                // SAFETY: The update owns the buffer until freed below.
                let units = unsafe {
                    std::slice::from_raw_parts(request.text, request.text_len)
                };
                assert_eq!(units, expected.as_slice());
            }

            // SAFETY: All reads are finished. Release the owning update once.
            unsafe { vu_owned_session_update_free(raw) };
        }
    }

    #[test]
    fn replacement_reply_preserves_ids_and_validates_utf16_readback() {
        let text: Vec<u16> = "a😀".encode_utf16().collect();
        let mut raw = VUReplacementReply {
            session_id: 7,
            operation_id: 8,
            readback_outcome: VU_SNAPSHOT_OUTCOME_AVAILABLE,
            readback: VUFieldSnapshot {
                text: text.as_ptr(),
                text_len: text.len(),
                selection: VUSelection {
                    start: 3,
                    length: 0,
                },
            },
        };

        // SAFETY: The UTF-16 buffer outlives the decoded snapshot.
        let reply = unsafe { raw.decode() }.unwrap();

        assert_eq!(reply.session_id, FieldSessionId(7));
        assert_eq!(reply.operation_id, OperationId(8));
        let Ok(snapshot) = reply.readback else {
            panic!("expected a replacement readback");
        };
        assert_eq!(snapshot.text(), text.as_slice());
        assert_eq!(snapshot.selection().start(), 3);
        assert_eq!(snapshot.selection().length(), 0);

        // The caret would split the emoji's surrogate pair.
        raw.readback.selection.start = 2;
        // SAFETY: Only the selection changed. The buffer is still valid.
        assert_eq!(
            unsafe { raw.decode() }.err(),
            Some(VU_STATUS_INVALID_SNAPSHOT)
        );

        raw.readback_outcome = u32::MAX;
        // SAFETY: Unknown outcomes do not read the snapshot.
        assert_eq!(
            unsafe { raw.decode() }.err(),
            Some(VU_STATUS_INVALID_SNAPSHOT_REPLY)
        );
    }

    #[test]
    fn replacement_mismatch_has_its_own_failure_code() {
        assert_eq!(
            FieldSessionFailure::ReplacementReadbackMismatch.ffi_code(),
            VU_SESSION_FAILURE_REPLACEMENT_READBACK_MISMATCH
        );
    }

    fn invalid_field_facts() -> Vec<VUFieldInputFacts> {
        let mut cases = Vec::new();
        for invalid in [2, u32::MAX] {
            cases.push(VUFieldInputFacts {
                can_read_text_and_selection: invalid,
                can_set_selection: 1,
                is_password: 0,
                composition: VU_COMPOSITION_INACTIVE,
                is_multiline: 1,
            });
            cases.push(VUFieldInputFacts {
                can_read_text_and_selection: 1,
                can_set_selection: invalid,
                is_password: 0,
                composition: VU_COMPOSITION_INACTIVE,
                is_multiline: 1,
            });
            cases.push(VUFieldInputFacts {
                can_read_text_and_selection: 1,
                can_set_selection: 1,
                is_password: invalid,
                composition: VU_COMPOSITION_INACTIVE,
                is_multiline: 1,
            });
            cases.push(VUFieldInputFacts {
                can_read_text_and_selection: 1,
                can_set_selection: 1,
                is_password: 0,
                composition: VU_COMPOSITION_INACTIVE,
                is_multiline: invalid,
            });
        }
        for invalid in [3, u32::MAX] {
            cases.push(VUFieldInputFacts {
                can_read_text_and_selection: 1,
                can_set_selection: 1,
                is_password: 0,
                composition: invalid,
                is_multiline: 1,
            });
        }
        cases
    }

    #[test]
    fn deletion_readback_resumes_queued_motion_through_abi() {
        use crate::field_session::test_support::prepare_pending_deletion;

        let created = vu_session_create();
        assert_eq!(created.status, VU_STATUS_OK);
        // SAFETY: the create result owns this standalone UI state.
        unsafe { vu_owned_ui_state_free(created.ui_state) };
        let (session_id, operation_id) = session_registry()
            .with_session(created.handle, prepare_pending_deletion)
            .ok()
            .expect("registered test session");

        let text: Vec<u16> = "two three".encode_utf16().collect();
        let reply = |outcome| VUDeletionReply {
            session_id,
            operation_id,
            readback_outcome: outcome,
            readback: VUFieldSnapshot {
                text: text.as_ptr(),
                text_len: text.len(),
                selection: VUSelection {
                    start: 0,
                    length: 0,
                },
            },
        };

        // SAFETY: the UTF-16 buffer remains alive across both calls.
        let invalid = unsafe {
            vu_session_reply_to_deletion(created.handle, reply(u32::MAX))
        };
        assert_eq!(invalid.status, VU_STATUS_INVALID_SNAPSHOT_REPLY);
        // SAFETY: an error result also owns its update.
        unsafe { vu_owned_session_update_free(invalid.update) };

        let deleted = unsafe {
            vu_session_reply_to_deletion(
                created.handle,
                reply(VU_SNAPSHOT_OUTCOME_AVAILABLE),
            )
        };
        assert_eq!(deleted.status, VU_STATUS_OK);
        assert_eq!(deleted.update.requests_len, 1);
        // SAFETY: The live update owns this single request.
        let write = unsafe { &*deleted.update.requests };
        assert_eq!(write.request_type, VU_REQUEST_WRITE_CLIPBOARD);
        assert_eq!(write.session_id, session_id);

        let result = vu_session_reply_to_clipboard_write(
            created.handle,
            VUClipboardWriteReply {
                session_id: write.session_id,
                operation_id: write.operation_id,
                success: 1,
            },
        );
        // SAFETY: The reply copied both IDs from this update.
        unsafe { vu_owned_session_update_free(deleted.update) };

        assert_eq!(result.status, VU_STATUS_OK);
        assert_eq!(result.update.failure, VU_SESSION_FAILURE_NONE);
        assert_eq!(result.update.requests_len, 2);
        // SAFETY: the live update owns the two requests.
        let requests =
            unsafe { std::slice::from_raw_parts(result.update.requests, 2) };
        assert_eq!(requests[0].request_type, VU_REQUEST_DISCARD_INPUTS);
        assert_eq!(requests[1].request_type, VU_REQUEST_READ_FIELD_SNAPSHOT);
        assert_eq!(requests[1].session_id, session_id);
        assert_ne!(requests[1].operation_id, operation_id);

        // SAFETY: the caller owns this update and is finished reading it.
        unsafe { vu_owned_session_update_free(result.update) };
        assert_eq!(vu_session_release(created.handle), VU_STATUS_OK);
    }

    mod clipboard_read {
        use super::*;
        use crate::field_session::test_support::prepare_pending_clipboard_read;

        fn pending_read() -> (VUSessionHandle, VUClipboardReadReply) {
            let created = vu_session_create();
            assert_eq!(created.status, VU_STATUS_OK);
            // SAFETY: The create result owns this standalone UI state.
            unsafe { vu_owned_ui_state_free(created.ui_state) };

            let update = session_registry()
                .with_session(created.handle, prepare_pending_clipboard_read)
                .ok()
                .expect("registered test session");
            let raw = VUOwnedSessionUpdate::from_update(update);

            assert_eq!(raw.requests_len, 1);
            // SAFETY: The live update owns one request.
            let request = unsafe { &*raw.requests };
            assert_eq!(request.request_type, VU_REQUEST_READ_CLIPBOARD);
            assert_eq!(request.session_id, created.handle);
            assert!(request.text.is_null());
            assert_eq!(request.text_len, 0);

            let reply = VUClipboardReadReply {
                session_id: request.session_id,
                operation_id: request.operation_id,
                has_text: 1,
                text: std::ptr::null(),
                text_len: 0,
            };
            // SAFETY: The reply only copied IDs from this update.
            unsafe { vu_owned_session_update_free(raw) };
            (created.handle, reply)
        }

        #[test]
        fn unavailable_text_finishes_but_an_empty_string_requests_a_snapshot() {
            for has_text in [0, 1] {
                let (handle, mut reply) = pending_read();
                reply.has_text = has_text;

                // SAFETY: Both cases have a zero-length buffer.
                let result = unsafe {
                    vu_session_reply_to_clipboard_read(handle, reply)
                };

                assert_eq!(result.status, VU_STATUS_OK);
                assert_eq!(result.update.failure, VU_SESSION_FAILURE_NONE);
                if has_text == 0 {
                    assert_eq!(result.update.requests_len, 0);
                } else {
                    assert_eq!(result.update.requests_len, 1);
                    // SAFETY: The live update owns one request.
                    let request = unsafe { &*result.update.requests };
                    assert_eq!(
                        request.request_type,
                        VU_REQUEST_READ_FIELD_SNAPSHOT
                    );
                }

                // SAFETY: All reads from this update are finished.
                unsafe { vu_owned_session_update_free(result.update) };
                assert_eq!(vu_session_release(handle), VU_STATUS_OK);
            }
        }

        #[test]
        fn invalid_replies_leave_the_read_pending_for_a_valid_retry() {
            let (handle, reply) = pending_read();
            let unpaired = [0xD800_u16];

            for (has_text, text, text_len) in [
                (2, std::ptr::null(), 0),
                (1, std::ptr::null(), 1),
                (1, unpaired.as_ptr(), MAX_UTF16_UNITS + 1),
                (1, unpaired.as_ptr(), 1),
            ] {
                let invalid = VUClipboardReadReply {
                    has_text,
                    text,
                    text_len,
                    ..reply
                };
                // SAFETY: Null and oversized buffers are rejected before
                // dereferencing. The only readable unit is alive above.
                let result = unsafe {
                    vu_session_reply_to_clipboard_read(handle, invalid)
                };

                assert_eq!(
                    result.status,
                    VU_STATUS_INVALID_CLIPBOARD_READ_REPLY
                );
                assert_eq!(result.update.requests_len, 0);
                // SAFETY: Each error also returns an owned update.
                unsafe { vu_owned_session_update_free(result.update) };
            }

            // SAFETY: The original reply is a valid empty string.
            let retry =
                unsafe { vu_session_reply_to_clipboard_read(handle, reply) };
            assert_eq!(retry.status, VU_STATUS_OK);
            assert_eq!(retry.update.requests_len, 1);
            // SAFETY: The update is no longer needed.
            unsafe { vu_owned_session_update_free(retry.update) };
            assert_eq!(vu_session_release(handle), VU_STATUS_OK);
        }

        #[test]
        fn put_owns_the_clipboard_text_while_waiting_for_the_field() {
            let (handle, mut reply) = pending_read();
            let expected: Vec<u16> =
                "e\u{301}\0\u{1F600}".encode_utf16().collect();
            let mut buffer = expected.clone();
            reply.text = buffer.as_ptr();
            reply.text_len = buffer.len();

            // SAFETY: The caller keeps the UTF-16 buffer alive through the call.
            let read =
                unsafe { vu_session_reply_to_clipboard_read(handle, reply) };
            buffer.fill(0);

            assert_eq!(read.status, VU_STATUS_OK);
            assert_eq!(read.update.requests_len, 1);
            // SAFETY: The live update owns one request.
            let request = unsafe { &*read.update.requests };
            assert_eq!(request.request_type, VU_REQUEST_READ_FIELD_SNAPSHOT);
            let snapshot = VUFieldSnapshotReply {
                session_id: request.session_id,
                operation_id: request.operation_id,
                outcome: VU_SNAPSHOT_OUTCOME_AVAILABLE,
                snapshot: VUFieldSnapshot {
                    text: std::ptr::null(),
                    text_len: 0,
                    selection: VUSelection {
                        start: 0,
                        length: 0,
                    },
                },
            };
            // SAFETY: The snapshot only copied IDs from this update.
            unsafe { vu_owned_session_update_free(read.update) };

            // SAFETY: The field is empty, so no buffer is borrowed.
            let planned =
                unsafe { vu_session_reply_to_snapshot(handle, snapshot) };

            assert_eq!(planned.status, VU_STATUS_OK);
            assert_eq!(planned.update.requests_len, 1);
            // SAFETY: The live update owns the request and its nonempty text.
            let edit = unsafe { &*planned.update.requests };
            assert_eq!(edit.request_type, VU_REQUEST_REPLACE_RANGE);
            assert_eq!(edit.text_len, expected.len());
            assert!(!edit.text.is_null());
            // SAFETY: The edit owns this buffer until the update is freed.
            let units =
                unsafe { std::slice::from_raw_parts(edit.text, edit.text_len) };
            assert_eq!(units, expected.as_slice());

            // SAFETY: All reads from this update are finished.
            unsafe { vu_owned_session_update_free(planned.update) };
            assert_eq!(vu_session_release(handle), VU_STATUS_OK);
        }
    }

    #[test]
    fn only_a_matching_clipboard_reply_resumes_queued_input_once() {
        use crate::field_session::test_support::prepare_pending_clipboard_write;

        for success in [0, 1] {
            let created = vu_session_create();
            assert_eq!(created.status, VU_STATUS_OK);
            // SAFETY: The create result owns this standalone UI state.
            unsafe { vu_owned_ui_state_free(created.ui_state) };

            let update = session_registry()
                .with_session(created.handle, prepare_pending_clipboard_write)
                .ok()
                .expect("registered test session");
            let raw = VUOwnedSessionUpdate::from_update(update);
            assert_eq!(raw.requests_len, 1);
            // SAFETY: The live update owns one request.
            let request = unsafe { &*raw.requests };
            assert_eq!(request.request_type, VU_REQUEST_WRITE_CLIPBOARD);
            let session_id = request.session_id;
            let operation_id = request.operation_id;
            // SAFETY: Only the copied IDs are needed after this point.
            unsafe { vu_owned_session_update_free(raw) };

            let reply = |session_id, operation_id, success| {
                vu_session_reply_to_clipboard_write(
                    created.handle,
                    VUClipboardWriteReply {
                        session_id,
                        operation_id,
                        success,
                    },
                )
            };

            for (result, status) in [
                (
                    reply(session_id, operation_id, 2),
                    VU_STATUS_INVALID_CLIPBOARD_WRITE_REPLY,
                ),
                (reply(session_id + 1, operation_id, success), VU_STATUS_OK),
                (reply(session_id, operation_id + 1, success), VU_STATUS_OK),
            ] {
                assert_eq!(result.status, status);
                assert_eq!(result.update.requests_len, 0);
                // SAFETY: Each reply returns its own update, including errors.
                unsafe { vu_owned_session_update_free(result.update) };
            }

            let result = reply(session_id, operation_id, success);

            assert_eq!(result.status, VU_STATUS_OK);
            assert_eq!(result.update.failure, VU_SESSION_FAILURE_NONE);
            assert_eq!(result.update.requests_len, 2);
            // SAFETY: The live update owns the two requests.
            let requests = unsafe {
                std::slice::from_raw_parts(result.update.requests, 2)
            };
            assert_eq!(requests[0].request_type, VU_REQUEST_DISCARD_INPUTS);
            assert_eq!(
                requests[1].request_type,
                VU_REQUEST_READ_FIELD_SNAPSHOT
            );
            assert_ne!(requests[1].operation_id, operation_id);
            // SAFETY: All reads are finished.
            unsafe { vu_owned_session_update_free(result.update) };

            let duplicate = reply(session_id, operation_id, success);

            assert_eq!(duplicate.status, VU_STATUS_OK);
            assert_eq!(duplicate.update.requests_len, 0);
            // SAFETY: The duplicate reply also returned an owned update.
            unsafe { vu_owned_session_update_free(duplicate.update) };
            assert_eq!(vu_session_release(created.handle), VU_STATUS_OK);
        }
    }

    #[test]
    fn history_step_reply_validates_dispatch_before_consuming_the_operation() {
        use crate::field_session::test_support::prepare_pending_undo;

        let text: Vec<u16> = "😀abc".encode_utf16().collect();
        for posted in [0, 1] {
            let created = vu_session_create();
            assert_eq!(created.status, VU_STATUS_OK);
            // SAFETY: the create result owns this standalone UI state.
            unsafe { vu_owned_ui_state_free(created.ui_state) };

            let operation_id = session_registry()
                .with_session(created.handle, prepare_pending_undo)
                .ok()
                .expect("registered test session");
            let reply = |posted, readback_outcome| VUHistoryStepReply {
                session_id: created.handle,
                operation_id: operation_id.0,
                posted,
                readback_outcome,
                readback: VUFieldSnapshot {
                    text: text.as_ptr(),
                    text_len: text.len(),
                    selection: VUSelection {
                        start: 2,
                        length: 1,
                    },
                },
            };

            for (invalid, expected) in [
                (
                    reply(2, VU_SNAPSHOT_OUTCOME_AVAILABLE),
                    VU_STATUS_INVALID_HISTORY_STEP_REPLY,
                ),
                (reply(posted, u32::MAX), VU_STATUS_INVALID_SNAPSHOT_REPLY),
            ] {
                // SAFETY: text remains readable throughout the call.
                let result = unsafe {
                    vu_session_reply_to_history_step(created.handle, invalid)
                };

                assert_eq!(result.status, expected);
                // SAFETY: the error result owns its update.
                unsafe { vu_owned_session_update_free(result.update) };
            }

            // SAFETY: text remains readable throughout the call.
            let result = unsafe {
                vu_session_reply_to_history_step(
                    created.handle,
                    reply(posted, VU_SNAPSHOT_OUTCOME_AVAILABLE),
                )
            };

            assert_eq!(result.status, VU_STATUS_OK);
            assert_eq!(result.update.failure, VU_SESSION_FAILURE_NONE);
            if posted == 1 {
                assert_eq!(result.update.requests_len, 1);
                // SAFETY: the live update owns one request.
                let request = unsafe { &*result.update.requests };
                assert_eq!(request.request_type, VU_REQUEST_SET_SELECTION);
                assert_eq!(request.session_id, created.handle);
                assert_eq!(request.range_start, 2);
                assert_eq!(request.range_length, 0);
            } else {
                assert_eq!(result.update.requests_len, 0);
            }

            // SAFETY: the caller has finished reading the owned update.
            unsafe { vu_owned_session_update_free(result.update) };
            assert_eq!(vu_session_release(created.handle), VU_STATUS_OK);
        }
    }

    mod vu_session_reply_to_input_delivery {
        use super::*;

        use crate::field_session::test_support::prepare_pending_delivery;

        #[test]
        fn decodes_each_delivery_outcome_tag() {
            use InputDeliveryOutcome::*;
            use std::mem::discriminant;

            for (tag, expected) in [
                (VU_INPUT_DELIVERY_OUTCOME_DELIVERED, Delivered),
                (VU_INPUT_DELIVERY_OUTCOME_REFUSED, Refused),
                (VU_INPUT_DELIVERY_OUTCOME_PARTIAL, Partial),
                (VU_INPUT_DELIVERY_OUTCOME_UNRESOLVED, Unresolved),
            ] {
                let decoded = InputDeliveryOutcome::from_ffi(tag).unwrap();
                assert_eq!(
                    discriminant(&decoded),
                    discriminant(&expected),
                    "tag {tag}"
                );
            }
        }

        #[test]
        fn unknown_delivery_outcome_returns_a_freeable_error() {
            let created = vu_session_create();
            assert_eq!(created.status, VU_STATUS_OK);
            // SAFETY: the create result owns this standalone UI state.
            unsafe { vu_owned_ui_state_free(created.ui_state) };

            let result = vu_session_reply_to_input_delivery(
                created.handle,
                VUInputDeliveryReply {
                    session_id: created.handle,
                    operation_id: 0,
                    outcome: u32::MAX,
                },
            );

            assert_eq!(result.status, VU_STATUS_INVALID_INPUT_DELIVERY_REPLY);
            assert_eq!(result.update.ui_state.status, result.status);
            assert_eq!(result.update.requests_len, 0);
            assert!(result.update.requests.is_null());
            // SAFETY: the caller owns the update even on error and frees it once.
            unsafe { vu_owned_session_update_free(result.update) };
            assert_eq!(vu_session_release(created.handle), VU_STATUS_OK);
        }

        #[test]
        fn delivered_receipt_returns_next_queued_input() {
            let created = vu_session_create();
            assert_eq!(created.status, VU_STATUS_OK);

            let handle = created.handle;

            // SAFETY: the create result owns this UI state; free it once we
            // don't need it
            unsafe { vu_owned_ui_state_free(created.ui_state) };

            let (session_id, x_operation_id) = session_registry()
                .with_session(handle, prepare_pending_delivery)
                .ok()
                .expect("test session should be registered");

            let result = vu_session_reply_to_input_delivery(
                handle,
                VUInputDeliveryReply {
                    session_id,
                    operation_id: x_operation_id,
                    outcome: VU_INPUT_DELIVERY_OUTCOME_DELIVERED,
                },
            );

            assert_eq!(result.status, VU_STATUS_OK);
            let update = result.update;

            assert_eq!(update.requests_len, 1);
            assert!(!update.requests.is_null());
            // SAFETY: the live update owns the one-element request array.
            let request = unsafe { &*update.requests };

            assert_eq!(request.request_type, VU_REQUEST_DELIVER_INPUTS);
            assert_eq!(request.session_id, session_id);
            assert_ne!(request.operation_id, x_operation_id);

            assert_eq!(request.input_ids_len, 1);
            assert!(!request.input_ids.is_null());
            // SAFETY: this request has one input ID, owned by the live update.
            assert_eq!(unsafe { *request.input_ids }, 4); // y

            // SAFETY: all reads are finished, free the owning update exactly
            // once.
            unsafe { vu_owned_session_update_free(update) };

            assert_eq!(vu_session_release(handle), VU_STATUS_OK);
        }
    }

    mod field_input_facts_decode {
        use super::*;

        #[test]
        fn preserves_each_boolean_and_all_composition_states() {
            for bits in 0_u32..16 {
                for (raw_composition, composition) in [
                    (VU_COMPOSITION_INACTIVE, CompositionState::Inactive),
                    (VU_COMPOSITION_ACTIVE, CompositionState::Active),
                    (VU_COMPOSITION_UNKNOWN, CompositionState::Unknown),
                ] {
                    let raw = VUFieldInputFacts {
                        can_read_text_and_selection: bits & 1,
                        can_set_selection: (bits >> 1) & 1,
                        is_password: (bits >> 2) & 1,
                        composition: raw_composition,
                        is_multiline: (bits >> 3) & 1,
                    };

                    let decoded = raw.decode();

                    assert_eq!(
                        decoded,
                        Ok(FieldInputFacts {
                            can_read_text_and_selection: bits & 1 != 0,
                            can_set_selection: bits & 2 != 0,
                            is_password: bits & 4 != 0,
                            composition,
                            is_multiline: bits & 8 != 0,
                        })
                    );
                }
            }
        }

        #[test]
        fn rejects_non_boolean_values_and_unknown_composition_numbers() {
            for (index, facts) in invalid_field_facts().into_iter().enumerate()
            {
                let decoded = facts.decode();

                assert_eq!(
                    decoded,
                    Err(VU_STATUS_INVALID_FIELD_INPUT_FACTS),
                    "invalid facts case {index}"
                );
            }
        }
    }

    mod submit_key_abi {
        use super::*;

        fn supported_field_facts() -> VUFieldInputFacts {
            VUFieldInputFacts {
                can_read_text_and_selection: 1,
                can_set_selection: 1,
                is_password: 0,
                composition: VU_COMPOSITION_INACTIVE,
                is_multiline: 1,
            }
        }

        fn assert_error_and_free(response: VUKeyResponse, status: u32) {
            assert_eq!(response.status, status);
            assert_eq!(response.update.ui_state.status, status);
            assert!(response.update.requests.is_null());
            assert_eq!(response.update.requests_len, 0);
            assert_eq!(response.update.failure, VU_SESSION_FAILURE_NONE);
            assert!(response.update.ui_state.pending_text.is_null());
            assert_eq!(response.update.ui_state.pending_text_len, 0);
            // SAFETY: original ABI result, freed exactly once.
            unsafe { vu_owned_session_update_free(response.update) };
        }

        #[test]
        fn malformed_inputs_return_freeable_errors_and_leave_session_usable() {
            let created = vu_session_create();
            assert_eq!(created.status, VU_STATUS_OK);
            // SAFETY: original ABI result, freed exactly once.
            unsafe { vu_owned_ui_state_free(created.ui_state) };

            let cases = [
                (99, 0, 0),
                (VU_KEY_CHARACTER, 0xD800, 0),
                (VU_KEY_CHARACTER, 0x110000, 0),
                (VU_KEY_ESCAPE, 'f' as u32, 0),
                (VU_KEY_CHARACTER, 'f' as u32, 16),
            ];
            for (index, (key_type, character_code_point, modifiers_held)) in
                cases.into_iter().enumerate()
            {
                let response = vu_session_submit_key(
                    created.handle,
                    index as u64 + 1,
                    VUKeyInput {
                        key_type,
                        character_code_point,
                        modifiers_held,
                    },
                    supported_field_facts(),
                );
                assert_error_and_free(response, VU_STATUS_INVALID_KEY_INPUT);
            }

            let response = vu_session_submit_key(
                created.handle,
                6,
                VUKeyInput {
                    key_type: VU_KEY_CHARACTER,
                    character_code_point: 'f' as u32,
                    modifiers_held: 0,
                },
                supported_field_facts(),
            );
            assert_eq!(response.status, VU_STATUS_OK);
            assert_eq!(response.decision, VU_KEY_PASS_THROUGH);
            assert_eq!(response.update.ui_state.mode, VU_MODE_INSERT);
            assert_eq!(response.update.ui_state.pending_text_len, 0);
            // SAFETY: original ABI result, freed exactly once.
            unsafe { vu_owned_session_update_free(response.update) };
            assert_eq!(vu_session_release(created.handle), VU_STATUS_OK);
        }

        #[test]
        fn malformed_facts_return_freeable_errors_without_starting_entry() {
            let created = vu_session_create();
            assert_eq!(created.status, VU_STATUS_OK);
            // SAFETY: original ABI result, freed exactly once.
            unsafe { vu_owned_ui_state_free(created.ui_state) };

            for (index, facts) in invalid_field_facts().into_iter().enumerate()
            {
                // Escape would start an operation if malformed facts were
                // accidentally accepted as an eligible field.
                let response = vu_session_submit_key(
                    created.handle,
                    index as u64 * 2 + 1,
                    VUKeyInput {
                        key_type: VU_KEY_ESCAPE,
                        character_code_point: 0,
                        modifiers_held: 0,
                    },
                    facts,
                );

                assert_error_and_free(
                    response,
                    VU_STATUS_INVALID_FIELD_INPUT_FACTS,
                );

                let response = vu_session_submit_key(
                    created.handle,
                    index as u64 * 2 + 2,
                    VUKeyInput {
                        key_type: VU_KEY_CHARACTER,
                        character_code_point: 'f' as u32,
                        modifiers_held: 0,
                    },
                    supported_field_facts(),
                );

                assert_eq!(response.status, VU_STATUS_OK);
                assert_eq!(response.decision, VU_KEY_PASS_THROUGH);
                assert_eq!(response.update.ui_state.mode, VU_MODE_INSERT);
                assert_eq!(response.update.ui_state.pending_text_len, 0);
                // SAFETY: original ABI result, freed exactly once.
                unsafe { vu_owned_session_update_free(response.update) };
            }

            assert_eq!(vu_session_release(created.handle), VU_STATUS_OK);
        }

        #[test]
        fn eligible_escape_returns_an_owned_snapshot_request() {
            let created = vu_session_create();
            assert_eq!(created.status, VU_STATUS_OK);
            // SAFETY: original create result, freed once.
            unsafe { vu_owned_ui_state_free(created.ui_state) };

            let response = vu_session_submit_key(
                created.handle,
                1,
                VUKeyInput {
                    key_type: VU_KEY_ESCAPE,
                    character_code_point: 0,
                    modifiers_held: 0,
                },
                supported_field_facts(),
            );

            assert_eq!(vu_session_release(created.handle), VU_STATUS_OK);
            assert_eq!(response.status, VU_STATUS_OK);
            assert_eq!(response.decision, VU_KEY_CONSUME);
            assert_eq!(response.update.ui_state.mode, VU_MODE_INSERT);
            assert_eq!(response.update.failure, VU_SESSION_FAILURE_NONE);
            assert_eq!(response.update.requests_len, 1);
            assert!(!response.update.requests.is_null());
            // SAFETY: the live update owns this one-element request array.
            let request = unsafe { &*response.update.requests };
            assert_eq!(request.request_type, VU_REQUEST_READ_FIELD_SNAPSHOT);
            assert_eq!(request.operation_id, 0);
            // SAFETY: all reads are finished and the update is freed once.
            unsafe { vu_owned_session_update_free(response.update) };
        }

        #[test]
        fn zero_and_released_handles_return_freeable_errors() {
            let created = vu_session_create();
            assert_eq!(created.status, VU_STATUS_OK);
            // SAFETY: original ABI result, freed exactly once.
            unsafe { vu_owned_ui_state_free(created.ui_state) };
            assert_eq!(vu_session_release(created.handle), VU_STATUS_OK);

            for handle in [0, created.handle] {
                let response = vu_session_submit_key(
                    handle,
                    1,
                    VUKeyInput {
                        key_type: VU_KEY_ESCAPE,
                        character_code_point: 0,
                        modifiers_held: 0,
                    },
                    supported_field_facts(),
                );
                assert_error_and_free(response, VU_STATUS_INVALID_HANDLE);
            }
        }
    }

    #[test]
    fn owned_discard_request_preserves_input_order_and_empty_lists() {
        use crate::field_session::protocol::{Mode, UiState};

        for expected in [&[9_u64, 2][..], &[]] {
            let update = FieldSessionUpdate {
                ui_state: UiState {
                    mode: Mode::Normal,
                    pending_input: String::new(),
                    notice: None,
                },
                requests: vec![PlatformRequest::DiscardInputs {
                    session_id: FieldSessionId(17),
                    input_ids: expected.iter().copied().map(InputId).collect(),
                }],
                failure: None,
            };

            let raw = VUOwnedSessionUpdate::from_update(update);

            assert_eq!(raw.requests_len, 1);
            assert!(!raw.requests.is_null());
            // SAFETY: the live update owns this one-element request array.
            let request = unsafe { &*raw.requests };
            assert_eq!(request.request_type, VU_REQUEST_DISCARD_INPUTS);
            assert_eq!(request.session_id, 17);
            assert_eq!(request.input_ids_len, expected.len());

            if expected.is_empty() {
                assert!(request.input_ids.is_null());
            } else {
                assert!(!request.input_ids.is_null());
                // SAFETY: the live request owns this many initialized IDs.
                let ids = unsafe {
                    std::slice::from_raw_parts(
                        request.input_ids,
                        request.input_ids_len,
                    )
                };
                assert_eq!(ids, expected);
            }

            // SAFETY: all reads are finished; release the original update once.
            unsafe { vu_owned_session_update_free(raw) };
        }
    }

    #[test]
    fn owned_ui_state_preserves_nonempty_utf8_until_freed() {
        use crate::field_session::protocol::{Mode, UiState};

        for pending in ["3f", "3fé😀\0x"] {
            let raw = VUOwnedUiState::from_ui_state(UiState {
                mode: Mode::Normal,
                pending_input: pending.to_owned(),
                notice: None,
            });
            assert_eq!(raw.status, VU_STATUS_OK);
            assert_eq!(raw.mode, VU_MODE_NORMAL);
            assert!(!raw.pending_text.is_null());
            assert_eq!(raw.pending_text_len, pending.len());

            // SAFETY: conversion transferred a live allocation of this length.
            let copied = unsafe {
                std::slice::from_raw_parts(
                    raw.pending_text,
                    raw.pending_text_len,
                )
                .to_vec()
            };
            // SAFETY: same private conversion used by creation; original
            // pointer and length, freed exactly once with no remaining borrow.
            unsafe { vu_owned_ui_state_free(raw) };
            assert_eq!(copied, pending.as_bytes());
        }
    }

    mod vu_key_input {
        use super::*;
        use crate::key::{Key, Modifiers};

        #[test]
        fn decodes_escape_without_character_payload() {
            let raw = VUKeyInput {
                key_type: VU_KEY_ESCAPE,
                character_code_point: 0,
                modifiers_held: 0,
            };

            let decoded = raw.decode().ok().expect("valid Escape");
            assert_eq!(decoded.key, Key::Escape);
            assert_eq!(decoded.modifiers, Modifiers::default());
        }

        #[test]
        fn rejects_code_point_above_unicode_range() {
            let raw = VUKeyInput {
                key_type: VU_KEY_CHARACTER,
                character_code_point: 0x110000,
                modifiers_held: 0,
            };

            assert!(matches!(
                raw.decode(),
                Err(KeyInputDecodeError::InvalidCharacterCodePoint)
            ));
        }

        #[test]
        fn rejects_unknown_key_type() {
            let raw = VUKeyInput {
                key_type: 99,
                character_code_point: 0,
                modifiers_held: 0,
            };

            assert!(matches!(
                raw.decode(),
                Err(KeyInputDecodeError::UnknownKey)
            ));
        }

        #[test]
        fn rejects_character_payload_for_escape() {
            let raw = VUKeyInput {
                key_type: VU_KEY_ESCAPE,
                character_code_point: 'f' as u32,
                modifiers_held: 0,
            };

            assert!(matches!(
                raw.decode(),
                Err(KeyInputDecodeError::UnexpectedCharacterCodePoint)
            ));
        }

        #[test]
        fn rejects_unknown_modifier_bits() {
            for modifiers_held in [16, VU_MODIFIER_SHIFT | 16] {
                let raw = VUKeyInput {
                    key_type: VU_KEY_CHARACTER,
                    character_code_point: 'f' as u32,
                    modifiers_held,
                };

                assert!(matches!(
                    raw.decode(),
                    Err(KeyInputDecodeError::UnknownModifiers)
                ));
            }
        }

        #[test]
        fn decodes_character_with_held_modifiers() {
            let raw = VUKeyInput {
                key_type: VU_KEY_CHARACTER,
                character_code_point: 'f' as u32,
                modifiers_held: VU_MODIFIER_SHIFT | VU_MODIFIER_CONTROL,
            };

            let decoded = raw.decode().ok().expect("valid key input");

            assert_eq!(decoded.key, Key::Character('f'));
            assert_eq!(
                decoded.modifiers,
                Modifiers {
                    shift: true,
                    control: true,
                    alt: false,
                    meta: false,
                }
            );
        }

        #[test]
        fn rejects_surrogate_code_point() {
            let raw = VUKeyInput {
                key_type: VU_KEY_CHARACTER,
                character_code_point: 0xD800,
                modifiers_held: 0,
            };

            assert!(matches!(
                raw.decode(),
                Err(KeyInputDecodeError::InvalidCharacterCodePoint)
            ));
        }
    }

    mod field_snapshot_decode {
        use super::*;

        #[test]
        fn accepts_null_pointer_for_empty_text() {
            let input = VUFieldSnapshot {
                text: std::ptr::null(),
                text_len: 0,
                selection: VUSelection {
                    start: 0,
                    length: 0,
                },
            };

            // SAFETY: null is permitted for zero-length text
            let result = unsafe { input.decode() };

            assert!(result.is_ok());
        }

        #[test]
        fn rejects_null_pointer_for_nonempty_text() {
            let input = VUFieldSnapshot {
                text: std::ptr::null(),
                text_len: 1,
                selection: VUSelection {
                    start: 0,
                    length: 0,
                },
            };

            // SAFETY: the function explicitly permits this input and
            // rejects it without accessing memory.
            let result = unsafe { input.decode() };

            assert_eq!(result.err(), Some(VU_STATUS_INVALID_SNAPSHOT));
        }

        #[test]
        fn rejects_text_lengths_too_large_for_a_rust_slice() {
            let text: Vec<u16> = "small text but we fake the text_len below"
                .encode_utf16()
                .collect();

            let input = VUFieldSnapshot {
                text: text.as_ptr(),
                text_len: MAX_UTF16_UNITS + 1,
                selection: VUSelection {
                    start: 0,
                    length: 0,
                },
            };

            // SAFETY: oversized lengths are rejected before accessing
            // the pointer, so the buffer need not contain text_len units.
            let result = unsafe { input.decode() };

            assert_eq!(result.err(), Some(VU_STATUS_INVALID_SNAPSHOT));
        }
    }
}
