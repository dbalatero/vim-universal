// Include the FFI interface as a module in this build
mod ffi;

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "Session integration follows in VIM-26")
)]
mod field_session;

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "Session integration follows in VIM-26")
)]
mod field_session_protocol;

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "Session integration follows in VIM-26")
)]
mod field_snapshot;

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "Session integration follows in VIM-26")
)]
mod key;

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "Session integration follows in VIM-26")
)]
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
