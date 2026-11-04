#ifndef VIM_UNIVERSAL_CORE_FFI_H
#define VIM_UNIVERSAL_CORE_FFI_H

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

#ifdef __cplusplus
}
#endif

#endif
