#[cfg(test)]
#[macro_use(assert_eq)]
extern crate pretty_assertions;

mod config;
mod ffi;
mod field_session;
mod field_snapshot;
mod grapheme;
mod key;
mod motion;
mod normal_entry;
mod pending_command;
mod registers;
mod user_facing_notice;
