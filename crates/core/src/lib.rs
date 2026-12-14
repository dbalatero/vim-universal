#[cfg(test)]
#[macro_use(assert_eq)]
extern crate pretty_assertions;

// Include the FFI interface as a module in this build
mod ffi;

mod field_session;

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "Session integration follows in VIM-26")
)]
mod field_session_protocol;

mod field_snapshot;

mod key;
mod normal_entry;

mod pending_command;

mod motion;
mod user_facing_notice;
