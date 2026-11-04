use super::GREETING;
use std::ffi::c_char;

/// Returns immutable, NUL-terminated UTF-8 static storage.
///
/// Callers must copy the string and never mutate or free it.
/// The pointer remains valid for the lifetime of the program.
/// This function performs no operations that can panic.
#[unsafe(no_mangle)]
pub extern "C" fn vim_universal_hello_world() -> *const c_char {
    GREETING.as_ptr()
}

#[cfg(test)]
mod tests {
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
