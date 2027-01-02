use crate::config::{ClipboardMode, ConfigStore};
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

const CR: u16 = b'\r' as u16;
const LF: u16 = b'\n' as u16;

impl RegisterValue {
    pub(crate) fn into_single_line(self) -> Self {
        let mut units = self.text.into_iter().peekable();

        let mut single_line: Vec<u16> = Vec::new();

        while let Some(unit) = units.next() {
            if unit == CR && units.peek() == Some(&LF) {
                // consume the next \n, so we don't convert \r\n into two spaces
                units.next();
            }

            if unit == CR || unit == LF {
                single_line.push(u16::from(b' '));
            } else {
                single_line.push(unit);
            }
        }

        Self {
            text: single_line,
            style: RegisterStyle::Characterwise,
        }
    }

    /// Given a value (text + style) we want to return a Vec of utf-16 text that
    /// expresses the text + style, but compressed into just text since that's
    /// all the clipboard can really store here.
    ///
    /// # Examples
    ///
    /// Register text | Style         | Clipboard text
    /// ------------- | ------------- | ---------------
    /// "cat"         | Characterwise | "cat"
    /// "cat"         | Linewise      | "cat\n"
    /// "cat\ndog"    | Linewise      | "cat\ndog\n"
    /// ""            | Linewise      | "\n"
    pub(crate) fn clipboard_text(&self) -> Vec<u16> {
        let mut text = self.text.clone();

        if matches!(self.style, RegisterStyle::Linewise) {
            text.push(LF);
        }

        text
    }
}

pub(crate) enum RegisterTarget {
    Default,
}

pub(crate) enum RegisterOperation {
    Change,
    Delete,
    Yank,
}

pub(crate) struct RegisterWrite {
    pub target: RegisterTarget,
    pub operation: RegisterOperation,
    pub value: RegisterValue,
}

pub(crate) struct Registers {
    config: ConfigStore,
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
    pub(crate) fn new(config: ConfigStore) -> Self {
        Self {
            config,
            unnamed: None,
        }
    }

    pub(crate) fn write(
        &mut self,
        write: RegisterWrite,
    ) -> Option<ClipboardWrite> {
        let RegisterWrite {
            target,
            operation: _operation,
            value,
        } = write;

        let clipboard_write = match self.clipboard_mode() {
            ClipboardMode::Independent => None,
            ClipboardMode::UnnamedPlus => Some(ClipboardWrite {
                text: value.clipboard_text(),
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
        match (target, self.clipboard_mode()) {
            (RegisterTarget::Default, ClipboardMode::Independent) => {
                self.unnamed.clone().map(PutSource::Local)
            }
            (RegisterTarget::Default, ClipboardMode::UnnamedPlus) => {
                Some(PutSource::SystemClipboard)
            }
        }
    }

    fn clipboard_mode(&self) -> ClipboardMode {
        self.config.get().clipboard.mode
    }

    /// Resolve clipboard text for a put without changing the unnamed register.
    ///
    /// If the text matches what the unnamed register would write, reuse its
    /// style. Otherwise, strip exactly one trailing LF, CRLF, or CR and treat
    /// the result as linewise. Text without a final break is characterwise.
    ///
    /// | Unnamed register | Clipboard | Put text | Style |
    /// | --- | --- | --- | --- |
    /// | Characterwise `"cat\n"` | `"cat\n"` | `"cat\n"` | Characterwise |
    /// | Linewise `"cat"` | `"cat\n"` | `"cat"` | Linewise |
    /// | Linewise `"cat"` | `"cat"` | `"cat"` | Characterwise |
    /// | Unset | `"cat\r\n"` | `"cat"` | Linewise |
    /// | Unset | `"cat\n\n"` | `"cat\n"` | Linewise |
    /// | Unset | `"\n"` | `""` | Linewise |
    pub(crate) fn resolve_clipboard_value(
        &self,
        mut clipboard_text: Vec<u16>,
    ) -> RegisterValue {
        if let Some(value) = &self.unnamed
            && value.clipboard_text() == clipboard_text
        {
            // If the clipboard matches what's in the register already, then we
            // can clone it and skip inference
            return value.clone();
        }

        // When linewise, we want to remove the \r and/or \n from the end
        let style = if clipboard_text.ends_with(&[CR, LF]) {
            clipboard_text.truncate(clipboard_text.len() - 2);

            RegisterStyle::Linewise
        } else if matches!(clipboard_text.last().copied(), Some(CR | LF)) {
            clipboard_text.pop();

            RegisterStyle::Linewise
        } else {
            RegisterStyle::Characterwise
        };

        RegisterValue {
            text: clipboard_text,
            style,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::test_support::{
        config_with_clipboard, independent_store, unnamed_plus_store,
    };
    use RegisterOperation::{Change, Delete, Yank};
    use RegisterStyle::{Characterwise, Linewise};
    use RegisterTarget::Default;

    fn value(text: &str, style: RegisterStyle) -> RegisterValue {
        RegisterValue {
            text: text.encode_utf16().collect(),
            style,
        }
    }

    fn default_write(
        operation: RegisterOperation,
        value: RegisterValue,
    ) -> RegisterWrite {
        RegisterWrite {
            target: Default,
            operation,
            value,
        }
    }

    #[test]
    fn existing_registers_follow_clipboard_mode_changes() {
        let config = independent_store();
        let mut registers = Registers::new(config.clone());
        let saved = value("cat", Characterwise);

        config.update(config_with_clipboard(ClipboardMode::UnnamedPlus));
        let write = registers.write(default_write(Yank, saved.clone()));

        assert_eq!(write.unwrap().text, saved.text);
        assert_eq!(
            registers.put_source(Default),
            Some(PutSource::SystemClipboard)
        );

        config.update(config_with_clipboard(ClipboardMode::Independent));

        assert_eq!(
            registers.put_source(Default),
            Some(PutSource::Local(saved))
        );

        let write =
            registers.write(default_write(Delete, value("dog", Linewise)));

        assert_eq!(write, None);
    }

    mod clipboard_text {
        use super::*;

        #[test]
        fn preserves_characterwise_text_verbatim() {
            for input in ["", "cat", "cat\n", "e\u{301}\r\n\u{1F600}"] {
                let saved = value(input, Characterwise);

                let text = saved.clipboard_text();

                assert_eq!(text, saved.text, "{input:?}");
            }
        }

        #[test]
        fn appends_one_newline_to_linewise_text() {
            for (input, expected) in [
                ("", "\n"),
                ("cat", "cat\n"),
                ("cat\ndog", "cat\ndog\n"),
                ("cat\r\ndog", "cat\r\ndog\n"),
                ("cat\n", "cat\n\n"),
            ] {
                let saved = value(input, Linewise);
                let expected: Vec<u16> = expected.encode_utf16().collect();

                let text = saved.clipboard_text();

                assert_eq!(text, expected, "{input:?}");
            }
        }
    }

    mod resolve_clipboard_value {
        use super::*;

        #[test]
        fn identical_clipboard_text_preserves_the_original_style() {
            for saved in [value("cat\n", Characterwise), value("cat", Linewise)]
            {
                let mut registers = Registers::new(unnamed_plus_store());
                let write = registers
                    .write(default_write(Yank, saved.clone()))
                    .unwrap();
                assert_eq!(
                    write.text,
                    "cat\n".encode_utf16().collect::<Vec<_>>()
                );

                let resolved = registers.resolve_clipboard_value(write.text);

                assert_eq!(resolved, saved);
            }
        }

        #[test]
        fn external_copy_overrides_the_put_without_changing_the_register() {
            let mut registers = Registers::new(unnamed_plus_store());
            let saved = value("cat", Linewise);
            registers.write(default_write(Yank, saved.clone()));

            // The local text is also "cat", but its clipboard form is "cat\n".
            let resolved = registers
                .resolve_clipboard_value("cat".encode_utf16().collect());

            assert_eq!(resolved, value("cat", Characterwise));
            assert_eq!(registers.unnamed, Some(saved));
        }

        #[test]
        fn infers_style_from_exactly_one_trailing_line_break() {
            let registers = Registers::new(unnamed_plus_store());

            for (input, expected, style) in [
                ("", "", Characterwise),
                ("cat", "cat", Characterwise),
                ("cat\ndog", "cat\ndog", Characterwise),
                ("cat\n", "cat", Linewise),
                ("cat\r", "cat", Linewise),
                ("cat\r\n", "cat", Linewise),
                ("\n", "", Linewise),
                ("cat\n\n", "cat\n", Linewise),
                ("cat\r\n\r\n", "cat\r\n", Linewise),
                ("e\u{301}\r\n\u{1F600}\n", "e\u{301}\r\n\u{1F600}", Linewise),
            ] {
                let text = input.encode_utf16().collect();

                let resolved = registers.resolve_clipboard_value(text);

                assert_eq!(resolved, value(expected, style), "{input:?}");
            }
        }
    }

    mod into_single_line {
        use super::*;

        #[test]
        fn replaces_each_line_break_with_one_space() {
            for (input, expected) in [
                ("one\ntwo", "one two"),
                ("one\rtwo", "one two"),
                ("one\r\ntwo", "one two"),
                ("one\n\ntwo", "one  two"),
                ("\r\none\r\r\ntwo\n", " one  two "),
            ] {
                for style in [Linewise, Characterwise] {
                    let original = value(input, style);

                    let flattened = original.into_single_line();

                    assert_eq!(
                        flattened,
                        value(expected, Characterwise),
                        "{style:?} {input:?}"
                    );
                }
            }
        }

        #[test]
        fn converts_linewise_text_without_adding_a_separator() {
            for input in ["", "cat", "  e\u{301}\t\u{1F600} "] {
                let original = value(input, Linewise);

                let flattened = original.into_single_line();

                assert_eq!(flattened, value(input, Characterwise));
            }
        }
    }

    mod independent {
        use super::*;

        #[test]
        fn an_empty_line_is_distinct_from_an_unset_register() {
            let mut registers = Registers::new(independent_store());
            let empty_line = value("", Linewise);

            assert_eq!(registers.put_source(Default), None);

            let write =
                registers.write(default_write(Delete, empty_line.clone()));

            assert_eq!(write, None);
            assert_eq!(
                registers.put_source(Default),
                Some(PutSource::Local(empty_line))
            );
        }

        #[test]
        fn writes_only_replace_the_local_value() {
            let mut registers = Registers::new(independent_store());

            for (operation, saved) in [
                (Yank, value("one two", Linewise)),
                (Delete, value("one ", Characterwise)),
                (Change, value("two", Characterwise)),
            ] {
                let write =
                    registers.write(default_write(operation, saved.clone()));

                assert_eq!(write, None);
                assert_eq!(
                    registers.put_source(Default),
                    Some(PutSource::Local(saved))
                );
            }
        }

        #[test]
        fn repeated_puts_preserve_the_register() {
            let mut registers = Registers::new(independent_store());
            let word = value("one ", Characterwise);
            registers.write(default_write(Delete, word.clone()));

            let expected = Some(PutSource::Local(word));
            assert_eq!(registers.put_source(Default), expected);
            assert_eq!(registers.put_source(Default), expected);
        }
    }

    mod unnamed_plus {
        use super::*;

        #[test]
        fn put_reads_the_system_clipboard_even_after_a_local_write() {
            let mut registers = Registers::new(unnamed_plus_store());
            let clipboard = Some(PutSource::SystemClipboard);

            assert_eq!(registers.put_source(Default), clipboard);

            registers
                .write(default_write(Delete, value("one ", Characterwise)));

            assert_eq!(registers.put_source(Default), clipboard);
        }

        #[test]
        fn writes_publish_clipboard_text_and_keep_the_local_value() {
            let mut registers = Registers::new(unnamed_plus_store());
            let unicode = "e\u{301}\u{1F600}";

            for (operation, saved, expected) in [
                (Yank, value("one\r\ntwo", Linewise), "one\r\ntwo\n"),
                (Delete, value("one ", Characterwise), "one "),
                (Change, value(unicode, Characterwise), unicode),
            ] {
                let text = expected.encode_utf16().collect();

                let write =
                    registers.write(default_write(operation, saved.clone()));

                assert_eq!(registers.unnamed.as_ref(), Some(&saved));
                assert_eq!(write, Some(ClipboardWrite { text }));
            }
        }
    }
}
