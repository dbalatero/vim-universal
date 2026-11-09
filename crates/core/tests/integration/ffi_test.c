#include "crates/core/include/VimUniversalCoreFFI.h"
#include <stdio.h>

int main(void) {
  // "a😀b" encoded as UTF-16.
  const uint16_t text[] = {0x0061, 0xD83D, 0xDE00, 0x0062};

  VUFieldSnapshot input = {
      .text = text,
      .text_len = sizeof(text) / sizeof(text[0]),
      .selection = {.start = 1, .length = 2},
  };

  VUValidationResult result = vu_validate_field_snapshot(input);

  if (result.status != VU_STATUS_OK) {
    fprintf(stderr, "Expected valid snapshot to succeed\n");
    return 1;
  }

  if (result.selection.start != 1 || result.selection.length != 2) {
    fprintf(stderr, "Expected selection to round-trip unchanged\n");
    return 1;
  }

  // Put the caret inside the emoji's surrogate pair.
  input.selection = (VUSelection){.start = 2, .length = 0};

  result = vu_validate_field_snapshot(input);

  if (result.status != VU_STATUS_INVALID_SNAPSHOT) {
    fprintf(stderr, "Expected split-surrogate selection to fail\n");
    return 1;
  }

  fprintf(stdout, "Integration test succeeded!\n");
  return 0;
}
