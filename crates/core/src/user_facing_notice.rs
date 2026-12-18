/// Rust selects the notice and its arguments. The UI localizes the message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserFacingNotice {
    Warning(UserFacingWarning),
    Error(UserFacingError),
}

impl UserFacingNotice {
    /// Codes are unique within a severity (e.g. W0001 and E0001).
    pub fn code(&self) -> u32 {
        match self {
            Self::Warning(warning) => warning.code(),
            Self::Error(error) => error.code(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserFacingError {
    SelectionReadbackMismatch,
    InputQueueOverflow { limit: u32 },
}

impl UserFacingError {
    pub fn code(&self) -> u32 {
        match self {
            Self::SelectionReadbackMismatch => 1,
            Self::InputQueueOverflow { .. } => 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserFacingWarning {
    UnsupportedCommand { command: UnsupportedCommand },
}

impl UserFacingWarning {
    pub fn code(&self) -> u32 {
        match self {
            Self::UnsupportedCommand { .. } => 1,
        }
    }
}

/// Only recognized commands can trigger an unsupported-command warning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsupportedCommand {
    FirstLine,
    LastLine,
    Put,
    VisualMode,
    Yank,
    YankLine,
}

impl UnsupportedCommand {
    pub fn keys(&self) -> &'static str {
        match self {
            Self::FirstLine => "gg",
            Self::LastLine => "G",
            Self::Put => "p",
            Self::VisualMode => "v",
            Self::Yank => "y",
            Self::YankLine => "yy",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_commands_share_a_warning_code_and_preserve_their_keys() {
        for (command, keys) in [
            (UnsupportedCommand::FirstLine, "gg"),
            (UnsupportedCommand::LastLine, "G"),
            (UnsupportedCommand::Put, "p"),
            (UnsupportedCommand::VisualMode, "v"),
            (UnsupportedCommand::Yank, "y"),
            (UnsupportedCommand::YankLine, "yy"),
        ] {
            let warning = UserFacingWarning::UnsupportedCommand { command };
            let notice = UserFacingNotice::Warning(warning);

            assert_eq!(notice.code(), 1);
            assert_eq!(command.keys(), keys);
        }
    }

    #[test]
    fn error_codes_are_stable_across_payloads() {
        let mismatch = UserFacingError::SelectionReadbackMismatch;
        assert_eq!(UserFacingNotice::Error(mismatch).code(), 1);

        for limit in [1, 64] {
            let overflow = UserFacingError::InputQueueOverflow { limit };

            assert_eq!(UserFacingNotice::Error(overflow).code(), 2);
        }
    }
}
