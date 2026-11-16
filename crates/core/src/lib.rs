// Include the FFI interface as a module in this build
mod ffi;
mod field_snapshot;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "VIM-35 session integration follows in the next PR"
    )
)]
mod key;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "Motion planning will be called by the VIM-33 ABI"
    )
)]
mod motion;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "VIM-35 session integration follows in the next PR"
    )
)]
mod pending_command;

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
