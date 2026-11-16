// Include the FFI interface as a module in this build
mod ffi;
mod field_session;
mod field_session_protocol;
mod field_snapshot;
mod key;
mod pending_command;

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "Motion planning will be called by the VIM-33 ABI"
    )
)]
mod motion;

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
