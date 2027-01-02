#ifndef VIM_UNIVERSAL_CORE_FFI_H
#define VIM_UNIVERSAL_CORE_FFI_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define VU_STATUS_OK 0U
#define VU_STATUS_INVALID_SNAPSHOT 1U
#define VU_STATUS_INVALID_HANDLE 2U
#define VU_STATUS_HANDLE_EXHAUSTED 3U
#define VU_STATUS_INTERNAL_ERROR 4U
#define VU_STATUS_UNSUPPORTED_RESPONSE 5U
#define VU_STATUS_INVALID_KEY_INPUT 6U
#define VU_STATUS_INVALID_FIELD_INPUT_FACTS 7U
#define VU_STATUS_INVALID_SNAPSHOT_REPLY 8U
#define VU_STATUS_INVALID_SELECTION_CHANGE_REPLY 9U
#define VU_STATUS_INVALID_INPUT_DELIVERY_REPLY 10U
#define VU_STATUS_INVALID_HISTORY_STEP_REPLY 11U
#define VU_STATUS_INVALID_CLIPBOARD_WRITE_REPLY 12U
#define VU_STATUS_INVALID_CLIPBOARD_READ_REPLY 13U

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
#define VU_MODE_VISUAL 2U

#define VU_USER_NOTICE_TYPE_NONE 0U
#define VU_USER_NOTICE_TYPE_WARNING 1U
#define VU_USER_NOTICE_TYPE_ERROR 2U

#define VU_USER_NOTICE_WARNING_UNSUPPORTED_COMMAND 1U
#define VU_USER_NOTICE_ERROR_SELECTION_READBACK_MISMATCH 1U
#define VU_USER_NOTICE_ERROR_INPUT_QUEUE_OVERFLOW 2U

/**
 * Use (severity, code) to select a localized message independently of the
 * operation's VU_SESSION_FAILURE_* value. VU_USER_NOTICE_TYPE_NONE clears
 * the message. Unused fields are zero or NULL.
 */
typedef struct {
  uint32_t severity;    // VU_USER_NOTICE_TYPE_*
  uint32_t code;        // VU_USER_NOTICE_WARNING_* or VU_USER_NOTICE_ERROR_*
  uint32_t queue_limit; // VU_USER_NOTICE_ERROR_INPUT_QUEUE_OVERFLOW

  // VU_USER_NOTICE_WARNING_UNSUPPORTED_COMMAND keys, UTF-8 without a NUL.
  // Static bytes valid while the library is loaded. Never free them.
  const uint8_t *command_keys;
  size_t command_keys_len; // Byte count
} VUUserFacingNotice;

/**
 * Owned UI snapshot, independent of the session's lifetime and later changes.
 * On success, mode is a VU_MODE_* tag and pending_text contains UTF-8 bytes
 * without a NUL terminator; pending_text_len counts bytes. Empty text uses NULL
 * and length zero. On failure, ignore mode. Text is NULL with length zero
 * and notice.severity is VU_USER_NOTICE_TYPE_NONE.
 * Release standalone states with vu_owned_ui_state_free. When embedded in a
 * VUOwnedSessionUpdate, release the enclosing update instead. Copying
 * this struct does not duplicate the allocation or its cleanup obligation.
 */
typedef struct {
  uint32_t status;
  uint32_t mode;
  const uint8_t *pending_text;
  size_t pending_text_len;
  VUUserFacingNotice notice;
} VUOwnedUiState;

#define VU_REQUEST_READ_FIELD_SNAPSHOT 0U
#define VU_REQUEST_SET_SELECTION 1U
#define VU_REQUEST_DISCARD_INPUTS 2U
#define VU_REQUEST_DELIVER_INPUTS 3U
#define VU_REQUEST_DELETE_RANGE 4U
#define VU_REQUEST_HISTORY_STEP 5U
#define VU_REQUEST_REPLACE_RANGE 6U
// Visual feedback only. No selection change or reply.
#define VU_REQUEST_HIGHLIGHT_RANGE 7U
#define VU_REQUEST_WRITE_CLIPBOARD 8U
#define VU_REQUEST_READ_CLIPBOARD 9U

#define VU_HISTORY_DIRECTION_UNDO 1U
#define VU_HISTORY_DIRECTION_REDO 2U

typedef struct {
  uint32_t request_type; // VU_REQUEST_*

  // VU_HISTORY_DIRECTION_* for HISTORY_STEP. Zero for other requests.
  uint32_t history_direction;

  // Field session ID the request belongs to
  uint64_t session_id;

  // Echo this ID in the reply. Zero for DISCARD_INPUTS and HIGHLIGHT_RANGE.
  uint64_t operation_id;

  // Ordered input IDs for DISCARD_INPUTS and DELIVER_INPUTS.
  // Valid until the owning update is freed.
  const uint64_t *input_ids;
  size_t input_ids_len;

  // Original UTF-16 range for SET_SELECTION, DELETE_RANGE, REPLACE_RANGE
  // and HIGHLIGHT_RANGE.
  // Zero for other requests.
  // SET_SELECTION with length zero places the caret at range_start.
  uint64_t range_start;
  uint64_t range_length;

  // REPLACE_RANGE and WRITE_CLIPBOARD. Copy before freeing the owning update.
  // Counts UTF-16 code units independently of range_length. No terminator.
  // Empty or unused text has a NULL pointer and zero length.
  const uint16_t *text;
  size_t text_len;
} VUPlatformRequest;

#define VU_SESSION_FAILURE_NONE 0U
#define VU_SESSION_FAILURE_SELECTION_CHANGE_REFUSED 1U
#define VU_SESSION_FAILURE_SNAPSHOT_ACQUISITION_FAILED 2U
#define VU_SESSION_FAILURE_FIELD_TARGET_UNAVAILABLE 3U
#define VU_SESSION_FAILURE_INVALID_PLANNING_CONTEXT 4U
#define VU_SESSION_FAILURE_SELECTION_READBACK_MISMATCH 5U
#define VU_SESSION_FAILURE_SELECTION_READBACK_UNAVAILABLE 6U
#define VU_SESSION_FAILURE_UNSUPPORTED_MODIFIED_INPUT 7U
#define VU_SESSION_FAILURE_SESSION_BUSY 8U
#define VU_SESSION_FAILURE_QUEUE_OVERFLOW_FAILURE 9U
#define VU_SESSION_FAILURE_DELETION_READBACK_MISMATCH 10U
#define VU_SESSION_FAILURE_REPLACEMENT_READBACK_MISMATCH 11U

typedef struct {
  VUOwnedUiState ui_state;
  // Ordered requests. Empty updates use NULL with a count of zero.
  const VUPlatformRequest *requests;
  size_t requests_len; // Element count.
  uint32_t failure;    // VU_SESSION_FAILURE_* for this session operation.
} VUOwnedSessionUpdate;

/**
 * Releases the nested UI text, request array, input IDs and replacement text.
 * Pass the original Rust-owned update exactly once with its pointers and
 * lengths intact. Finish reading all buffers before calling. Struct copies
 * share the same allocations. Do not free any nested buffers separately.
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

#define VU_SELECTION_CHANGE_OUTCOME_FINISHED 0U
#define VU_SELECTION_CHANGE_OUTCOME_UNRESOLVED 1U
#define VU_SELECTION_CHANGE_OUTCOME_REFUSED_BEFORE_CHANGE 2U

typedef struct {
  uint64_t session_id;
  uint64_t operation_id;
  uint32_t outcome;
  uint32_t readback_outcome;
  VUFieldSnapshot readback;
} VUSelectionChangeReply;

typedef struct {
  uint64_t session_id;
  uint64_t operation_id;
  uint32_t readback_outcome; // VU_SNAPSHOT_OUTCOME_*
  VUFieldSnapshot readback;
} VUDeletionReply;

typedef struct {
  uint64_t session_id;
  uint64_t operation_id;
  uint32_t readback_outcome; // VU_SNAPSHOT_OUTCOME_*
  VUFieldSnapshot readback;
} VUReplacementReply;

typedef struct {
  uint64_t session_id;
  uint64_t operation_id;
  uint32_t posted;           // 1 if the adapter posted the step, 0 otherwise.
  uint32_t readback_outcome; // VU_SNAPSHOT_OUTCOME_*
  VUFieldSnapshot readback;
} VUHistoryStepReply;

typedef struct {
  uint64_t session_id;
  uint64_t operation_id;
  uint32_t success; // 1 if the clipboard write succeeded, 0 otherwise.
} VUClipboardWriteReply;

typedef struct {
  uint64_t session_id;
  uint64_t operation_id;
  // 1 for a string (including empty), 0 if no text could be read.
  uint32_t has_text;
  const uint16_t *text;
  size_t text_len; // UTF-16 code units, excluding any terminator.
} VUClipboardReadReply;

#define VU_INPUT_DELIVERY_OUTCOME_DELIVERED 0U
#define VU_INPUT_DELIVERY_OUTCOME_REFUSED 1U
// Terminal: the adapter confirmed delivery of a nonempty prefix and released
// the nonempty remainder, all of which it knows was never sent.
#define VU_INPUT_DELIVERY_OUTCOME_PARTIAL 2U
// Use when any input's delivery is still uncertain, even after a confirmed
// prefix. Rust keeps the operation pending for a later definitive receipt.
#define VU_INPUT_DELIVERY_OUTCOME_UNRESOLVED 3U

typedef struct {
  uint64_t session_id;
  uint64_t operation_id;
  uint32_t outcome;
} VUInputDeliveryReply;

typedef struct {
  uint32_t status;
  VUOwnedSessionUpdate update;
} VUSessionUpdateResult;

VUSessionUpdateResult vu_session_reply_to_snapshot(VUSessionHandle handle,
                                                   VUFieldSnapshotReply reply);

/**
 * Echo the session and operation IDs from the SET_SELECTION request.
 * Only FINISHED with AVAILABLE readback borrows the snapshot text. Keep its
 * UTF-16 storage readable and unchanged until this call returns.
 * Free result.update once with vu_owned_session_update_free on every result.
 */
VUSessionUpdateResult
vu_session_reply_to_selection_change(VUSessionHandle handle,
                                     VUSelectionChangeReply reply);

/**
 * Report the field's text and selection after a deletion attempt. Copy
 * session_id and operation_id from the DELETE_RANGE request.
 *
 * If readback_outcome is AVAILABLE, keep the UTF-16 text readable and
 * unchanged until this call returns. If the read failed or the field is
 * gone, set readback_outcome to ACQUISITION_FAILED or TARGET_UNAVAILABLE,
 * respectively, and zero-initialize readback.
 *
 * Unknown outcomes return VU_STATUS_INVALID_SNAPSHOT_REPLY. The caller
 * must free result.update once with vu_owned_session_update_free, even on
 * error.
 */
VUSessionUpdateResult vu_session_reply_to_deletion(VUSessionHandle handle,
                                                   VUDeletionReply reply);

/**
 * Echo both IDs from the REPLACE_RANGE request. Report the observed text
 * and selection before any separate caret adjustment. For AVAILABLE, keep
 * the UTF-16 readback readable and unchanged until this call returns.
 * Otherwise zero-initialize readback. Unknown outcomes return
 * VU_STATUS_INVALID_SNAPSHOT_REPLY. Free result.update exactly once with
 * vu_owned_session_update_free on every result.
 */
VUSessionUpdateResult vu_session_reply_to_replacement(VUSessionHandle handle,
                                                      VUReplacementReply reply);

/**
 * Echo both IDs from the HISTORY_STEP request. Report the observed field
 * state even if the adapter could not post the step. For AVAILABLE, keep
 * the UTF-16 text readable and unchanged until this call returns.
 * Otherwise zero-initialize readback.
 *
 * Invalid posted values return VU_STATUS_INVALID_HISTORY_STEP_REPLY.
 * Unknown readback outcomes return VU_STATUS_INVALID_SNAPSHOT_REPLY.
 * Free result.update once with vu_owned_session_update_free on every result.
 */
VUSessionUpdateResult
vu_session_reply_to_history_step(VUSessionHandle handle,
                                 VUHistoryStepReply reply);

/**
 * Echo both IDs from READ_CLIPBOARD. For has_text == 1, keep the UTF-16
 * buffer readable and unchanged until this call returns. Rust copies the
 * text. NULL with zero length represents an empty string. For has_text == 0,
 * the buffer is ignored. Invalid flags, NULL with nonzero length, oversized
 * buffers and malformed UTF-16 return VU_STATUS_INVALID_CLIPBOARD_READ_REPLY.
 * Free result.update once with vu_owned_session_update_free on every result.
 */
VUSessionUpdateResult
vu_session_reply_to_clipboard_read(VUSessionHandle handle,
                                   VUClipboardReadReply reply);

/**
 * Echo both IDs after WRITE_CLIPBOARD finishes, even if the write failed.
 * Invalid success values return VU_STATUS_INVALID_CLIPBOARD_WRITE_REPLY.
 * Free result.update once with vu_owned_session_update_free on every result.
 */
VUSessionUpdateResult
vu_session_reply_to_clipboard_write(VUSessionHandle handle,
                                    VUClipboardWriteReply reply);

VUSessionUpdateResult
vu_session_reply_to_input_delivery(VUSessionHandle handle,
                                   VUInputDeliveryReply reply);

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
  uint32_t is_multiline;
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
