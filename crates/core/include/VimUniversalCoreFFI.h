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

#define VU_STATUS_OK 0
#define VU_STATUS_INVALID_SNAPSHOT 1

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

#ifdef __cplusplus
}
#endif

#endif
