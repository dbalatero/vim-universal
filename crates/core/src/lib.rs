// Include the FFI interface as a module in this build
mod ffi;
mod field_snapshot;

use std::ffi::CStr;

static GREETING: &CStr = c"Hello from Rust 👋";

pub fn greeting() -> &'static str {
    GREETING.to_str().expect("greeting is valid UTF-8")
}

#[cfg(test)]
mod tests {
    use super::greeting;

    #[test]
    fn returns_expected_greeting() {
        assert_eq!(greeting(), "Hello from Rust 👋")
    }
}
