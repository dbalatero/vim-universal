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
 * Release with vu_owned_ui_state_free after copying any needed data. Copying
 * this struct does not duplicate the allocation or its cleanup obligation.
 */
typedef struct {
  uint32_t status;
  uint32_t mode;
  const uint8_t *pending_text;
  size_t pending_text_len;
} VUOwnedUiState;

typedef struct {
  // VU_STATUS_OK, VU_STATUS_HANDLE_EXHAUSTED, or VU_STATUS_INTERNAL_ERROR.
  uint32_t status;
  // Nonzero on success; zero on failure. Release separately from ui_state.
  VUSessionHandle handle;
  // Initial UI snapshot; its status matches the enclosing result's status.
  // Pass to vu_owned_ui_state_free, including on failure.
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
 * Removes the session and drops its Rust-owned state before returning success.
 * Returns VU_STATUS_OK on success, or
 * VU_STATUS_INVALID_HANDLE if the handle is zero, unknown, or already released.
 * Returns VU_STATUS_INTERNAL_ERROR for a poisoned lock or caught unwinding
 * panic; this status does not confirm cleanup. A poisoned registry is not
 * recovered. Clear the caller's stored handle after OK or INVALID_HANDLE.
 * Concurrent releases of a live handle yield one OK and then INVALID_HANDLE,
 * provided no internal error occurs. Repeated release is not a successful
 * no-op.
 *
 * Release only owns Rust cleanup. It cannot cancel dispatched host work or free
 * adapter-owned targets/resources; the adapter retains those until safe
 * cleanup.
 * Previously returned UI snapshots remain valid and require separate cleanup
 * with vu_owned_ui_state_free.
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
 * vu_session_create. Does not release the session itself.
 *
 * Pass the unmodified state exactly once after copying any needed text into
 * caller-owned storage. Empty/error states with NULL text are safe to free.
 * Copying the struct does not duplicate ownership: do not free multiple copies
 * or access the text after freeing it. Do not free the buffer with free().
 * The buffer remains valid independently of the session until this call.
 */
void vu_owned_ui_state_free(VUOwnedUiState state);

#ifdef __cplusplus
}
#endif

#endif
