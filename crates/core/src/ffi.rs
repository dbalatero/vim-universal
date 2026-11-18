mod session_registry;

use super::GREETING;
use std::ffi::c_char;

use crate::{
    ffi::session_registry::{SessionRegistryError, session_registry},
    field_snapshot::FieldSnapshot,
};

const MAX_UTF16_UNITS: usize = isize::MAX as usize / size_of::<u16>();

/// Returns immutable, NUL-terminated UTF-8 static storage.
///
/// Callers must copy the string and never mutate or free it.
/// The pointer remains valid for the lifetime of the program.
/// This function performs no operations that can panic.
#[unsafe(no_mangle)]
pub extern "C" fn vim_universal_hello_world() -> *const c_char {
    GREETING.as_ptr()
}

/// Validates a field's UTF-16 text and selection range.
///
/// Returns the selection unchanged with VU_STATUS_OK on success.
/// Otherwise, returns VU_STATUS_INVALID_SNAPSHOT; the returned
/// selection must be ignored.
///
/// Borrows the text only for this call. Does not modify or retain it,
/// or change the host field.
///
/// Null pointers with nonzero lengths and lengths exceeding Rust's
/// slice-size limit return VU_STATUS_INVALID_SNAPSHOT without
/// accessing the text. Zero-length input does not access the pointer.
///
/// # Safety
///
/// For a non-null pointer with a nonzero length within the size
/// limit, the caller must provide properly aligned storage for
/// text_len initialized u16 units in one allocation. That memory
/// must remain readable and unmodified for the entire call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vu_validate_field_snapshot(
    input: VUFieldSnapshot,
) -> VUValidationResult {
    let missing_text_pointer = input.text.is_null() && input.text_len != 0;

    // Rust slices cannot occupy more than isize::MAX bytes, so we calculate that
    // based off the size of UTF-16 units (u16)
    let text_too_large = input.text_len > MAX_UTF16_UNITS;

    if missing_text_pointer || text_too_large {
        return VUValidationResult::invalid_snapshot();
    }

    let text: &[u16] = if input.text_len == 0 {
        &[]
    } else {
        // SAFETY: the caller guarantees align, initialized storage for text_len
        // units in one allocation, valid and unchanged during this call.
        // We checked null and size limits above.
        unsafe { std::slice::from_raw_parts(input.text, input.text_len) }
    };

    match FieldSnapshot::new(
        text,
        input.selection.start,
        input.selection.length,
    ) {
        Ok(_) => VUValidationResult {
            status: VU_STATUS_OK,
            selection: input.selection,
        },
        Err(_) => VUValidationResult::invalid_snapshot(),
    }
}

const VU_STATUS_OK: u32 = 0;
const VU_STATUS_INVALID_SNAPSHOT: u32 = 1;
const VU_STATUS_INVALID_HANDLE: u32 = 2;
const VU_STATUS_HANDLE_EXHAUSTED: u32 = 3;
const VU_STATUS_INTERNAL_ERROR: u32 = 4;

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

#[repr(C)]
pub struct VUValidationResult {
    // Integer status code indicating success or a validation error.
    status: u32,

    // The input selection, unchanged. Valid only on success.
    selection: VUSelection,
}

impl VUValidationResult {
    fn invalid_snapshot() -> Self {
        Self {
            status: VU_STATUS_INVALID_SNAPSHOT,
            // A bit awkward that we need a selection field when invalid, but
            // this is just a quirk of the FFI interop
            selection: VUSelection {
                start: 0,
                length: 0,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owned_ui_state_preserves_nonempty_utf8_until_freed() {
        use crate::field_session_protocol::{Mode, UiState};

        for pending in ["3f", "3fé😀\0x"] {
            let raw = VUOwnedUiState::from_ui_state(UiState {
                mode: Mode::Normal,
                pending_input: pending.to_owned(),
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

    mod hello_world {
        use super::vim_universal_hello_world;
        use std::ffi::CStr;

        #[test]
        fn returns_static_nul_terminated_greeting() {
            let first = vim_universal_hello_world();
            assert!(!first.is_null());

            for _ in 0..3 {
                let ptr = vim_universal_hello_world();
                assert_eq!(ptr, first);

                // SAFETY: this is returning valid, immuutable, NUL-terminated storage lasting for the
                // lifetime of this program
                let greeting = unsafe { CStr::from_ptr(ptr) };

                assert_eq!(
                    greeting.to_bytes_with_nul(),
                    "Hello from Rust 👋\0".as_bytes()
                );
            }
        }
    }

    mod vu_validate_field_snapshot {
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
            let result = unsafe { vu_validate_field_snapshot(input) };

            assert_eq!(result.status, VU_STATUS_OK);
            assert_eq!(result.selection.start, 0);
            assert_eq!(result.selection.length, 0);
        }

        #[test]
        fn returns_valid_selection_unchanged() {
            let text: Vec<u16> = "a😀b".encode_utf16().collect();

            let input = VUFieldSnapshot {
                text: text.as_ptr(),
                text_len: text.len(),
                selection: VUSelection {
                    start: 1,
                    length: 2,
                },
            };

            // SAFETY: text owns initialized, aligned storage that remains
            // alive and unmodified throughout the call.
            let result = unsafe { vu_validate_field_snapshot(input) };

            assert_eq!(result.status, VU_STATUS_OK);
            assert_eq!(result.selection.start, 1);
            assert_eq!(result.selection.length, 2);
        }

        #[test]
        fn rejects_selection_inside_surrogate_pair() {
            let text: Vec<u16> = "😀".encode_utf16().collect();

            let input = VUFieldSnapshot {
                text: text.as_ptr(),
                text_len: text.len(),
                selection: VUSelection {
                    start: 1,
                    length: 0,
                },
            };

            // SAFETY: text remains alive and unmodified during the call.
            let result = unsafe { vu_validate_field_snapshot(input) };

            assert_eq!(result.status, VU_STATUS_INVALID_SNAPSHOT);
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
            let result = unsafe { vu_validate_field_snapshot(input) };

            assert_eq!(result.status, VU_STATUS_INVALID_SNAPSHOT);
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
            let result = unsafe { vu_validate_field_snapshot(input) };

            assert_eq!(result.status, VU_STATUS_INVALID_SNAPSHOT);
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

/// Owned UI snapshot independent of the session's lifetime and later changes.
/// On success, mode is a `VU_MODE_*` tag and text is UTF-8 without a NUL
/// terminator; length counts bytes. Empty text uses null and length zero.
/// On failure, mode is ignored and text is null with length zero.
/// The caller must use `vu_owned_ui_state_free` for cleanup. Copying this value
/// does not duplicate ownership of its buffer.
#[repr(C)]
pub struct VUOwnedUiState {
    status: u32,
    mode: u32,
    pending_text: *const u8,
    pending_text_len: usize,
}

impl VUOwnedUiState {
    fn for_error(status: u32) -> Self {
        Self {
            status,
            mode: 0,
            pending_text: std::ptr::null(),
            pending_text_len: 0,
        }
    }

    fn from_ui_state(ui: crate::field_session_protocol::UiState) -> Self {
        use crate::field_session_protocol::Mode;

        let mode = match ui.mode {
            Mode::Insert => VU_MODE_INSERT,
            Mode::Normal => VU_MODE_NORMAL,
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
        }
    }
}

/// Releases the pending-text allocation in `vu_session_create`'s `ui_state`.
/// Empty/error results are safe to free. Does not release the session itself.
///
/// # Safety
///
/// `state` must be the unmodified `ui_state` returned by `vu_session_create`.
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
