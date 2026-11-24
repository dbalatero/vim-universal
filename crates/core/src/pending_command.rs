use crate::{key::Key, motion::FindDirection};

enum PendingCommandState {
    ReadingCommand,
    AwaitFindTarget { direction: FindDirection },
}

pub(crate) struct PendingCommand {
    count: Option<u32>,
    state: PendingCommandState,
}

const MAX_COUNT: u32 = 999_999_999;

impl PendingCommand {
    pub fn new() -> Self {
        Self {
            count: None,
            state: PendingCommandState::ReadingCommand,
        }
    }

    pub fn display_text(&self) -> String {
        let count = match self.count {
            Some(count) => count.to_string(),
            None => String::new(),
        };

        let suffix = match &self.state {
            PendingCommandState::ReadingCommand => "",
            PendingCommandState::AwaitFindTarget { direction } => {
                match direction {
                    FindDirection::Forward => "f",
                    FindDirection::Backward => "F",
                }
            }
        };

        format!("{count}{suffix}")
    }

    pub fn handle_key(&mut self, key: Key) -> VimParseResult {
        if key == Key::Escape {
            *self = Self::new();
            return VimParseResult::Canceled;
        }

        match &self.state {
            PendingCommandState::ReadingCommand => {
                // Detect whether we're extending the current `count` with a
                // digit - if so we can return Pending here since counts are
                // always pending.
                if self.try_extend_count(key) {
                    return VimParseResult::Pending;
                }

                let direction = match key {
                    Key::Character('b') => {
                        let motion = VimMotion::WordBackward {
                            count: self.count.unwrap_or(1),
                        };

                        *self = Self::new();
                        return VimParseResult::Complete(VimCommand::Move(
                            motion,
                        ));
                    }
                    Key::Character('f') => FindDirection::Forward,
                    Key::Character('F') => FindDirection::Backward,
                    Key::Character('i') => {
                        *self = Self::new();
                        return VimParseResult::Complete(
                            VimCommand::EnterInsertMode,
                        );
                    }
                    Key::Character('w') => {
                        let motion = VimMotion::WordForward {
                            count: self.count.unwrap_or(1),
                        };

                        *self = Self::new();
                        return VimParseResult::Complete(VimCommand::Move(
                            motion,
                        ));
                    }
                    _ => {
                        *self = Self::new();
                        return VimParseResult::Unsupported;
                    }
                };

                self.state = PendingCommandState::AwaitFindTarget { direction };
                VimParseResult::Pending
            }
            PendingCommandState::AwaitFindTarget { direction } => {
                let target = match key {
                    Key::Character(target)
                        if target.is_ascii_graphic() || target == ' ' =>
                    {
                        target
                    }
                    _ => {
                        *self = Self::new();
                        return VimParseResult::Unsupported;
                    }
                };

                let motion = VimMotion::FindCharacter {
                    count: self.count.unwrap_or(1),
                    direction: *direction,
                    target,
                };

                *self = Self::new();
                VimParseResult::Complete(VimCommand::Move(motion))
            }
        }
    }

    fn try_extend_count(&mut self, key: Key) -> bool {
        let Key::Character(digit @ '0'..='9') = key else {
            return false;
        };

        let digit = digit.to_digit(10).unwrap();

        if self.count.is_some() || digit != 0 {
            self.count = Some(
                self.count
                    .unwrap_or(0)
                    .saturating_mul(10)
                    .saturating_add(digit)
                    .min(MAX_COUNT),
            );
            return true;
        }

        false
    }
}

/// A motion that can move the caret or supply a range to an operator.
pub(crate) enum VimMotion {
    // b
    WordBackward {
        count: u32,
    },
    // f
    FindCharacter {
        count: u32,
        direction: FindDirection,
        target: char,
    },
    // w
    WordForward {
        count: u32,
    },
}

/// A complete Vim editing intent.
pub(crate) enum VimCommand {
    EnterInsertMode,

    /// Move the caret using a motion without an operator.
    Move(VimMotion),
}

pub(crate) enum VimParseResult {
    /// More input is needed to complete this cmd
    Pending,

    /// Input is complete, pending input can be cleared & this command can fire
    Complete(VimCommand),

    /// Unfinished command input was canceled
    Canceled,

    /// Input is unsupported. We can clear the unfinished command
    Unsupported,
}

#[cfg(test)]
mod tests {
    use super::*;

    mod handle_key {
        use super::*;

        #[test]
        fn plain_b_uses_count_one_after_a_counted_b() {
            let mut pending = PendingCommand::new();

            let prefix = pending.handle_key(Key::Character('3'));
            assert!(matches!(prefix, VimParseResult::Pending));

            for expected in [3, 1] {
                let result = pending.handle_key(Key::Character('b'));

                assert!(matches!(
                    result,
                    VimParseResult::Complete(VimCommand::Move(
                        VimMotion::WordBackward { count }
                    )) if count == expected
                ));
                assert!(pending.display_text().is_empty());
            }
        }

        #[test]
        fn idle_i_completes_enter_insert_mode() {
            let mut pending = PendingCommand::new();

            let result = pending.handle_key(Key::Character('i'));

            assert!(matches!(
                result,
                VimParseResult::Complete(VimCommand::EnterInsertMode)
            ));
            assert!(pending.display_text().is_empty());
        }

        #[test]
        fn i_after_find_is_a_target_not_a_mode_change() {
            for (key, expected_direction) in [
                ('f', FindDirection::Forward),
                ('F', FindDirection::Backward),
            ] {
                let mut pending = PendingCommand::new();
                assert!(matches!(
                    pending.handle_key(Key::Character(key)),
                    VimParseResult::Pending
                ));

                let result = pending.handle_key(Key::Character('i'));

                assert!(matches!(
                    result,
                    VimParseResult::Complete(VimCommand::Move(
                        VimMotion::FindCharacter {
                            count: 1,
                            direction,
                            target: 'i',
                        }
                    )) if direction == expected_direction
                ));
                assert!(pending.display_text().is_empty());
            }
        }

        #[test]
        fn completes_backward_find_with_multidigit_count_including_zero() {
            let mut pending = PendingCommand::new();
            for character in "20F".chars() {
                assert!(matches!(
                    pending.handle_key(Key::Character(character)),
                    VimParseResult::Pending
                ));
            }
            assert_eq!(pending.display_text(), "20F");
            assert!(matches!(
                pending.handle_key(Key::Character('e')),
                VimParseResult::Complete(VimCommand::Move(
                    VimMotion::FindCharacter {
                        count: 20,
                        direction: FindDirection::Backward,
                        target: 'e',
                    }
                ))
            ));
            assert_eq!(pending.display_text(), "");
        }

        #[test]
        fn saturates_count_and_keeps_display_bounded() {
            let mut pending = PendingCommand::new();
            for _ in 0..100 {
                assert!(matches!(
                    pending.handle_key(Key::Character('9')),
                    VimParseResult::Pending
                ));
                assert!(pending.display_text().len() <= 9);
            }
            assert_eq!(pending.display_text(), "999999999");
            // Even a zero after saturation must remain part of the count.
            assert!(matches!(
                pending.handle_key(Key::Character('0')),
                VimParseResult::Pending
            ));
            assert_eq!(pending.display_text(), "999999999");
            assert!(matches!(
                pending.handle_key(Key::Character('f')),
                VimParseResult::Pending
            ));
            assert_eq!(pending.display_text(), "999999999f");
            assert!(matches!(
                pending.handle_key(Key::Character('e')),
                VimParseResult::Complete(VimCommand::Move(
                    VimMotion::FindCharacter {
                        count: 999_999_999,
                        direction: FindDirection::Forward,
                        target: 'e',
                    }
                ))
            ));
            assert_eq!(pending.display_text(), "");
        }

        #[test]
        fn leading_zero_is_unsupported_and_does_not_start_a_count() {
            let mut pending = PendingCommand::new();
            assert!(matches!(
                pending.handle_key(Key::Character('0')),
                VimParseResult::Unsupported
            ));
            assert_eq!(pending.display_text(), "");
            pending.handle_key(Key::Character('f'));
            assert_eq!(pending.display_text(), "f");
            assert!(matches!(
                pending.handle_key(Key::Character('e')),
                VimParseResult::Complete(VimCommand::Move(
                    VimMotion::FindCharacter { count: 1, .. }
                ))
            ));
        }

        #[test]
        fn unsupported_input_clears_prefix_and_count() {
            for (prefix, unsupported) in [("3", '?'), ("3f", 'é'), ("3F", '\n')]
            {
                let mut pending = PendingCommand::new();
                for character in prefix.chars() {
                    assert!(matches!(
                        pending.handle_key(Key::Character(character)),
                        VimParseResult::Pending
                    ));
                }
                assert!(matches!(
                    pending.handle_key(Key::Character(unsupported)),
                    VimParseResult::Unsupported
                ));
                assert_eq!(pending.display_text(), "");

                pending.handle_key(Key::Character('f'));
                assert_eq!(pending.display_text(), "f");
                assert!(matches!(
                    pending.handle_key(Key::Character('e')),
                    VimParseResult::Complete(VimCommand::Move(
                        VimMotion::FindCharacter {
                            count: 1,
                            direction: FindDirection::Forward,
                            target: 'e',
                        }
                    ))
                ));
            }
        }

        #[test]
        fn accepts_space_and_command_letters_as_find_targets() {
            for target in [' ', 'f', 'F', 'w', 'i'] {
                let mut pending = PendingCommand::new();
                pending.handle_key(Key::Character('f'));
                assert!(matches!(
                    pending.handle_key(Key::Character(target)),
                    VimParseResult::Complete(VimCommand::Move(
                        VimMotion::FindCharacter {
                            count: 1,
                            direction: FindDirection::Forward,
                            target: actual_target,
                        }
                    )) if actual_target == target
                ));
                assert_eq!(pending.display_text(), "");
            }
        }

        #[test]
        fn displays_explicit_one_but_omits_default_count() {
            for prefix in ["f", "1f"] {
                let mut pending = PendingCommand::new();
                for character in prefix.chars() {
                    assert!(matches!(
                        pending.handle_key(Key::Character(character)),
                        VimParseResult::Pending
                    ));
                }
                assert_eq!(pending.display_text(), prefix);
                assert!(matches!(
                    pending.handle_key(Key::Character('e')),
                    VimParseResult::Complete(VimCommand::Move(
                        VimMotion::FindCharacter { count: 1, .. }
                    ))
                ));
                assert_eq!(pending.display_text(), "");
            }
        }

        #[test]
        fn escape_cancels_find_and_resets_count_for_next_command() {
            let mut pending = PendingCommand::new();

            for character in ['3', 'f'] {
                assert!(matches!(
                    pending.handle_key(Key::Character(character)),
                    VimParseResult::Pending
                ));
            }
            assert_eq!(pending.display_text(), "3f");

            assert!(matches!(
                pending.handle_key(Key::Escape),
                VimParseResult::Canceled
            ));
            assert_eq!(pending.display_text(), "");

            assert!(matches!(
                pending.handle_key(Key::Character('f')),
                VimParseResult::Pending
            ));
            assert_eq!(pending.display_text(), "f");
            assert!(matches!(
                pending.handle_key(Key::Character('e')),
                VimParseResult::Complete(VimCommand::Move(
                    VimMotion::FindCharacter {
                        count: 1,
                        direction: FindDirection::Forward,
                        target: 'e',
                    }
                ))
            ));
            assert_eq!(pending.display_text(), "");
        }

        #[test]
        fn preserves_count_and_treats_digit_after_find_as_target() {
            let mut pending = PendingCommand::new();

            assert!(matches!(
                pending.handle_key(Key::Character('3')),
                VimParseResult::Pending
            ));
            assert_eq!(pending.display_text(), "3");

            assert!(matches!(
                pending.handle_key(Key::Character('f')),
                VimParseResult::Pending
            ));
            assert_eq!(pending.display_text(), "3f");

            assert!(matches!(
                pending.handle_key(Key::Character('2')),
                VimParseResult::Complete(VimCommand::Move(
                    VimMotion::FindCharacter {
                        count: 3,
                        direction: FindDirection::Forward,
                        target: '2',
                    }
                ))
            ));
            assert_eq!(pending.display_text(), "");
        }

        #[test]
        fn completes_forward_find_and_clears_pending_input() {
            // Basic test of `fe`
            let mut pending = PendingCommand::new();

            assert!(matches!(
                pending.handle_key(Key::Character('f')),
                VimParseResult::Pending
            ));
            assert_eq!(pending.display_text(), "f");

            let result = pending.handle_key(Key::Character('e'));

            assert!(matches!(
                result,
                VimParseResult::Complete(VimCommand::Move(
                    VimMotion::FindCharacter {
                        count: 1,
                        direction: FindDirection::Forward,
                        target: 'e',
                    }
                ))
            ));
            assert_eq!(pending.display_text(), "");
        }
    }
}
