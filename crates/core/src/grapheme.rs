/// An offset measured in UTF-16 code units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Utf16Offset(pub(crate) u64);
