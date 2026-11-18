#ifndef VIM_UNIVERSAL_CORE_FFI_H
#define VIM_UNIVERSAL_CORE_FFI_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/**
 * Returns immutable, NUL-terminated UTF-8 static storage.
 * The pointer remains valid for the lifetime of the program.
 * Callers must copy the string for their own use and must
 * never mutate or free the returned storage.
 * No Rust panic crosses this interface.
 */
const char *vim_universal_hello_world(void);

#define VU_STATUS_OK 0U
#define VU_STATUS_INVALID_SNAPSHOT 1U
#define VU_STATUS_INVALID_HANDLE 2U
#define VU_STATUS_HANDLE_EXHAUSTED 3U
#define VU_STATUS_INTERNAL_ERROR 4U
#define VU_STATUS_UNSUPPORTED_RESPONSE 5U
#define VU_STATUS_INVALID_KEY_INPUT 6U
#define VU_STATUS_INVALID_FIELD_INPUT_FACTS 7U
#define VU_STATUS_INVALID_SNAPSHOT_REPLY 8U
#define VU_STATUS_INVALID_CARET_CHANGE_REPLY 9U

/**
 * Opaque ID owned by this loaded Rust library's session registry, not a
 * pointer. Zero is invalid. Issued IDs are never reused within this registry's
 * lifetime. Copying an ID does not retain the session or transfer ownership. Do
 * not pass it to free(), persist it across process runs, or use it after
 * release. The caller coordinates one release for each successful creation.
 *
 * Lifecycle calls are synchronous and serialize registry access with a mutex;
 * they may wait for another caller. Concurrent calls have no guaranteed order.
 * Callers must also synchronize their own storage of the handle.
 * An unwinding Rust panic is caught and reported as VU_STATUS_INTERNAL_ERROR.
 * Process-aborting failures, such as allocation failure, are not recoverable
 * through these status codes. A panic while holding the registry lock poisons
 * it; subsequent lifecycle calls return VU_STATUS_INTERNAL_ERROR.
 */
typedef uint64_t VUSessionHandle;

#define VU_MODE_INSERT 0U
#define VU_MODE_NORMAL 1U

/**
 * Owned UI snapshot, independent of the session's lifetime and later changes.
 * On success, mode is a VU_MODE_* tag and pending_text contains UTF-8 bytes
 * without a NUL terminator; pending_text_len counts bytes. Empty text uses NULL
 * and length zero. On failure, ignore mode; text is NULL with length zero.
 * Release standalone states with vu_owned_ui_state_free. When embedded in a
 * VUOwnedSessionUpdate, release the enclosing update instead. Copying
 * this struct does not duplicate the allocation or its cleanup obligation.
 */
typedef struct {
  uint32_t status;
  uint32_t mode;
  const uint8_t *pending_text;
  size_t pending_text_len;
} VUOwnedUiState;

#define VU_REQUEST_READ_FIELD_SNAPSHOT 0U
#define VU_REQUEST_SET_CARET 1U

typedef struct {
  uint32_t request_type; // VU_REQUEST_*
  // Return both IDs with the reply to this request.
  uint64_t session_id;
  uint64_t operation_id;
  // UTF-16 offset for SET_CARET. Zero for READ_FIELD_SNAPSHOT.
  uint64_t caret_position;
} VUPlatformRequest;

#define VU_SESSION_FAILURE_NONE 0U
#define VU_SESSION_FAILURE_CARET_CHANGE_REFUSED 1U
#define VU_SESSION_FAILURE_SNAPSHOT_ACQUISITION_FAILED 2U
#define VU_SESSION_FAILURE_FIELD_TARGET_UNAVAILABLE 3U
#define VU_SESSION_FAILURE_INVALID_PLANNING_CONTEXT 4U
#define VU_SESSION_FAILURE_CARET_READBACK_MISMATCH 5U
#define VU_SESSION_FAILURE_CARET_READBACK_UNAVAILABLE 6U
#define VU_SESSION_FAILURE_UNSUPPORTED_MODIFIED_INPUT 7U
#define VU_SESSION_FAILURE_SESSION_BUSY 8U

typedef struct {
  VUOwnedUiState ui_state;
  // Ordered requests. Empty updates use NULL with a count of zero.
  const VUPlatformRequest *requests;
  size_t requests_len; // Element count.
  uint32_t failure;    // VU_SESSION_FAILURE_* for this session operation.
} VUOwnedSessionUpdate;

/**
 * Releases the nested UI text and request array. Pass the original Rust-owned
 * update exactly once with its pointers and lengths intact. Finish reading
 * both buffers before calling. Struct copies share the same allocations.
 * Do not free the nested UI state or request array separately.
 */
void vu_owned_session_update_free(VUOwnedSessionUpdate update);

#define VU_SNAPSHOT_OUTCOME_AVAILABLE 0U
#define VU_SNAPSHOT_OUTCOME_ACQUISITION_FAILED 1U
#define VU_SNAPSHOT_OUTCOME_TARGET_UNAVAILABLE 2U

typedef struct {
  // VU_STATUS_OK, VU_STATUS_HANDLE_EXHAUSTED, or VU_STATUS_INTERNAL_ERROR.
  uint32_t status;

  // Nonzero on success; zero on failure. Release separately from ui_state.
  VUSessionHandle handle;

  // Free once with vu_owned_ui_state_free, including on error.
  VUOwnedUiState ui_state;
} VUSessionCreateResult;

/**
 * Creates a session in Insert mode with empty pending input.
 * Does not acquire a native field or activate Normal mode.
 * On success, returns VU_STATUS_OK and a nonzero handle.
 * On failure, returns an error status and handle zero.
 * The caller must release each successfully created session.
 * The result also owns its initial UI snapshot. Pass result.ui_state to
 * vu_owned_ui_state_free on both success and failure. Freeing this snapshot
 * does not release the session, and releasing the session does not free it.
 * VU_STATUS_HANDLE_EXHAUSTED means no further IDs can be allocated without
 * overflow; releasing existing sessions does not make their IDs reusable.
 * VU_STATUS_INTERNAL_ERROR means the registry lock is poisoned or an unwinding
 * Rust panic was caught. No usable handle is returned in either failure case.
 */
VUSessionCreateResult vu_session_create(void);
/**
 * Removes the session and drops its Rust-owned state before returning
 * success. Returns VU_STATUS_OK on success, or VU_STATUS_INVALID_HANDLE if
 * the handle is zero, unknown, or already released. Returns
 * VU_STATUS_INTERNAL_ERROR for a poisoned lock or caught unwinding panic;
 * this status does not confirm cleanup. A poisoned registry is not
 * recovered. Clear the caller's stored handle after OK or INVALID_HANDLE.
 * Concurrent releases of a live handle yield one OK and then
 * INVALID_HANDLE, provided no internal error occurs. Repeated release is
 * not a successful no-op.
 *
 * Release only owns Rust cleanup. It cannot cancel dispatched host work or
 * free adapter-owned targets/resources; the adapter retains those until
 * safe cleanup. Previously returned snapshots and updates remain valid
 * until freed.
 */
uint32_t vu_session_release(VUSessionHandle handle);

typedef struct {
  // Offset where the selection begins, in UTF-16 code units
  uint64_t start;

  // Number of selected UTF-16 code units. Zero means no selection, just a
  // blinking caret
  uint64_t length;
} VUSelection;

typedef struct {
  // UTF-16 text owned by the caller. Rust borrows it only during
  // this call. NULL with zero length represents empty text;
  // NULL with nonzero length is rejected without reading memory.
  const uint16_t *text;

  // Number of readable uint16_t units at text.
  // No null terminator is required or counted.
  size_t text_len;

  // Current selection within text, measured from its beginning.
  VUSelection selection;
} VUFieldSnapshot;

/**
 * Echo both IDs from the read-field-snapshot request. For
 * VU_SNAPSHOT_OUTCOME_AVAILABLE, the caller owns snapshot.text and must keep
 * its UTF-16 storage readable and unchanged until the reply call returns.
 * For ACQUISITION_FAILED or TARGET_UNAVAILABLE, pass a zero-initialized
 * snapshot. Rust forwards the reported failure without reading the payload.
 * An unknown outcome yields VU_STATUS_INVALID_SNAPSHOT_REPLY.
 */
typedef struct {
  uint64_t session_id;
  uint64_t operation_id;
  uint32_t outcome;
  VUFieldSnapshot snapshot;
} VUFieldSnapshotReply;

#define VU_CARET_CHANGE_OUTCOME_FINISHED 0U
#define VU_CARET_CHANGE_OUTCOME_UNRESOLVED 1U
#define VU_CARET_CHANGE_OUTCOME_REFUSED_BEFORE_CHANGE 2U

typedef struct {
  uint64_t session_id;
  uint64_t operation_id;
  uint32_t outcome;
  uint32_t readback_outcome;
  VUFieldSnapshot readback;
} VUCaretChangeReply;

typedef struct {
  uint32_t status;
  VUOwnedSessionUpdate update;
} VUSessionUpdateResult;

VUSessionUpdateResult vu_session_reply_to_snapshot(VUSessionHandle handle,
                                                   VUFieldSnapshotReply reply);

/**
 * Echo the session and operation IDs from the SET_CARET request.
 * Only FINISHED with AVAILABLE readback borrows the snapshot text. Keep its
 * UTF-16 storage readable and unchanged until this call returns.
 * Free result.update once with vu_owned_session_update_free on every result.
 */
VUSessionUpdateResult
vu_session_reply_to_caret_change(VUSessionHandle handle,
                                 VUCaretChangeReply reply);

typedef struct {
  // Integer status code indicating success or a validation error.
  uint32_t status;

  // The input selection, unchanged. Valid only on success.
  VUSelection selection;
} VUValidationResult;

/**
 * Validates the field's UTF-16 text and selection without changing either.
 * Returns VU_STATUS_OK and the unchanged selection on success, or
 * VU_STATUS_INVALID_SNAPSHOT on failure. Ignore the selection on failure.
 *
 * Borrows the text only for this call; does not retain, modify, or free it.
 * No Rust panic unwinds across this interface.
 *
 * NULL with nonzero length and lengths exceeding Rust's slice-size limit
 * are rejected before accessing memory. The limit is isize::MAX bytes,
 * divided by sizeof(uint16_t). Zero-length input does not access the pointer.
 *
 * For a non-NULL pointer with a nonzero length within that limit, the caller
 * must provide aligned storage containing text_len initialized uint16_t units
 * in one allocation. The storage must remain readable and unmodified for the
 * entire call. The caller remains responsible for the pointer's validity.
 */
VUValidationResult vu_validate_field_snapshot(VUFieldSnapshot input);

/**
 * Frees the pending-text buffer owned by the ui_state returned from
 * vu_session_create. For key responses, free the entire update with
 * vu_owned_session_update_free.
 *
 * Pass the unmodified state exactly once after copying any needed text into
 * caller-owned storage. Empty/error states with NULL text are safe to free.
 * Copying the struct does not duplicate ownership: do not free multiple copies
 * or access the text after freeing it. Do not free the buffer with free().
 * The buffer remains valid independently of the session until this call.
 */
void vu_owned_ui_state_free(VUOwnedUiState state);

#define VU_KEY_CHARACTER 0U
#define VU_KEY_ESCAPE 1U

#define VU_MODIFIER_SHIFT 1U
#define VU_MODIFIER_CONTROL 2U
#define VU_MODIFIER_ALT 4U
#define VU_MODIFIER_META 8U

typedef struct {
  // One of the VU_KEY_* enum values
  uint32_t key_type;

  // Unicode scalar for VU_KEY_CHARACTER; zero for other key types
  uint32_t character_code_point;

  // Bitwise OR of VU_MODIFIER_* flags; zero == none held
  uint32_t modifiers_held;
} VUKeyInput;

#define VU_KEY_PASS_THROUGH 0U
#define VU_KEY_CONSUME 1U
#define VU_KEY_DEFER 2U

typedef struct {
  // OK (0) vs error code
  uint32_t status;

  // What should the platform do with the key? This is ignored if we return an
  // error code in status
  uint32_t decision;

  // Free once with vu_owned_session_update_free, including on error.
  VUOwnedSessionUpdate update;
} VUKeyResponse;

#define VU_COMPOSITION_INACTIVE 0
#define VU_COMPOSITION_ACTIVE 1
#define VU_COMPOSITION_UNKNOWN 2

typedef struct {
  uint32_t can_read_text_and_selection;
  uint32_t can_set_selection;
  uint32_t is_password;
  uint32_t composition;
} VUFieldInputFacts;

/**
 * Submits one neutral key and returns its immediate decision and owned session
 * update. input_id is assigned by the caller and must be unique within this
 * session, including across failed submissions. This slice does not validate
 * uniqueness or retain/replay native events. Input is passed by value; no input
 * is borrowed.
 *
 * On VU_STATUS_OK, decision gives the immediate key disposition. The update
 * contains the UI state, ordered platform requests, and any session failure.
 * On ABI errors, ignore decision and mode. On every result, free
 * result.update exactly once with vu_owned_session_update_free.
 *
 * VU_STATUS_INVALID_FIELD_INPUT_FACTS rejects invalid booleans or composition.
 * VU_STATUS_INVALID_KEY_INPUT rejects unknown key types, invalid Unicode scalar
 * values, nonzero Escape payloads, and unknown modifier bits before accessing
 * the session. VU_STATUS_INVALID_HANDLE rejects zero, unknown, or released IDs.
 * VU_STATUS_INTERNAL_ERROR reports lock poisoning or a caught unwinding panic;
 * it does not guarantee that session state is unchanged. Aborting failures
 * remain fatal. Registry access is synchronous and mutex-serialized; concurrent
 * calls have no guaranteed order. Callers must serialize their event ordering.
 */
VUKeyResponse vu_session_submit_key(VUSessionHandle handle, uint64_t input_id,
                                    VUKeyInput input, VUFieldInputFacts facts);

#ifdef __cplusplus
}
#endif

#endif
