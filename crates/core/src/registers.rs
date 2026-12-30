use crate::motion::MotionRangeKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RegisterStyle {
    Characterwise,
    Linewise,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RegisterValue {
    pub text: Vec<u16>,
    pub style: RegisterStyle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClipboardMode {
    Independent,
    UnnamedPlus,
}

pub(crate) enum RegisterTarget {
    Default,
}

pub(crate) enum RegisterOperation {
    Change,
    Delete,
    Yank,
}

pub(crate) struct Registers {
    clipboard_mode: ClipboardMode,
    unnamed: Option<RegisterValue>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ClipboardWrite {
    pub text: Vec<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PutSource {
    Local(RegisterValue),
    SystemClipboard,
}

impl From<&MotionRangeKind> for RegisterStyle {
    fn from(kind: &MotionRangeKind) -> Self {
        match kind {
            MotionRangeKind::Characterwise(_) => Self::Characterwise,
            MotionRangeKind::Linewise => Self::Linewise,
        }
    }
}

impl Registers {
    pub(crate) fn new(clipboard_mode: ClipboardMode) -> Self {
        Self {
            clipboard_mode,
            unnamed: None,
        }
    }

    pub(crate) fn write(
        &mut self,
        target: RegisterTarget,
        _operation: RegisterOperation,
        value: RegisterValue,
    ) -> Option<ClipboardWrite> {
        let clipboard_write = match self.clipboard_mode {
            ClipboardMode::Independent => None,
            ClipboardMode::UnnamedPlus => Some(ClipboardWrite {
                text: value.text.clone(),
            }),
        };

        match target {
            RegisterTarget::Default => {
                self.unnamed = Some(value);
            }
        }

        clipboard_write
    }

    pub(crate) fn put_source(
        &self,
        target: RegisterTarget,
    ) -> Option<PutSource> {
        match (target, self.clipboard_mode) {
            (RegisterTarget::Default, ClipboardMode::Independent) => {
                self.unnamed.clone().map(PutSource::Local)
            }
            (RegisterTarget::Default, ClipboardMode::UnnamedPlus) => {
                Some(PutSource::SystemClipboard)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use RegisterOperation::{Change, Delete, Yank};
    use RegisterStyle::{Characterwise, Linewise};
    use RegisterTarget::Default;

    fn value(text: &str, style: RegisterStyle) -> RegisterValue {
        RegisterValue {
            text: text.encode_utf16().collect(),
            style,
        }
    }

    mod independent {
        use super::*;

        #[test]
        fn an_empty_line_is_distinct_from_an_unset_register() {
            let mut registers = Registers::new(ClipboardMode::Independent);
            let empty_line = value("", Linewise);

            assert_eq!(registers.put_source(Default), None);

            let write = registers.write(Default, Delete, empty_line.clone());

            assert_eq!(write, None);
            assert_eq!(
                registers.put_source(Default),
                Some(PutSource::Local(empty_line))
            );
        }

        #[test]
        fn writes_only_replace_the_local_value() {
            let mut registers = Registers::new(ClipboardMode::Independent);

            for (operation, saved) in [
                (Yank, value("one two", Linewise)),
                (Delete, value("one ", Characterwise)),
                (Change, value("two", Characterwise)),
            ] {
                let write = registers.write(Default, operation, saved.clone());

                assert_eq!(write, None);
                assert_eq!(
                    registers.put_source(Default),
                    Some(PutSource::Local(saved))
                );
            }
        }

        #[test]
        fn repeated_puts_preserve_the_register() {
            let mut registers = Registers::new(ClipboardMode::Independent);
            let word = value("one ", Characterwise);
            registers.write(Default, Delete, word.clone());

            let expected = Some(PutSource::Local(word));
            assert_eq!(registers.put_source(Default), expected);
            assert_eq!(registers.put_source(Default), expected);
        }
    }

    mod unnamed_plus {
        use super::*;

        #[test]
        fn put_reads_the_system_clipboard_even_after_a_local_write() {
            let mut registers = Registers::new(ClipboardMode::UnnamedPlus);
            let clipboard = Some(PutSource::SystemClipboard);

            assert_eq!(registers.put_source(Default), clipboard);

            registers.write(Default, Delete, value("one ", Characterwise));

            assert_eq!(registers.put_source(Default), clipboard);
        }

        #[test]
        fn writes_publish_the_exact_utf16_and_keep_the_local_style() {
            let mut registers = Registers::new(ClipboardMode::UnnamedPlus);

            for (operation, saved) in [
                (Yank, value("one\r\ntwo", Linewise)),
                (Delete, value("one ", Characterwise)),
                (Change, value("e\u{301}\u{1F600}", Characterwise)),
            ] {
                let write = registers.write(Default, operation, saved.clone());

                assert_eq!(registers.unnamed.as_ref(), Some(&saved));
                assert_eq!(write, Some(ClipboardWrite { text: saved.text }));
            }
        }
    }
}
