use crate::{
    field_session::protocol::{HistoryDirection, Mode},
    key::{
        Key::{Character as Char, Escape},
        VimKey,
        VimModifiers::{Ctrl, Plain},
    },
    motion::{
        FindDirection, FindLanding, LineMotion, PreferredColumn,
        QuoteTextObject,
    },
    user_facing_notice::UnsupportedCommand,
};

enum PendingCommandState {
    ReadingCommand,
    AwaitFindTarget {
        direction: FindDirection,
        landing: FindLanding,
    },
    AwaitReplaceTarget,
    AwaitInnerTextObject,
    AwaitGCommand,
}

struct PendingOperator {
    operator: VimOperator,
    count: Option<u32>,
}

pub(crate) struct PendingCommand {
    count: Option<u32>,
    state: PendingCommandState,
    pending_operator: Option<PendingOperator>,
}

const MAX_COUNT: u32 = 999_999_999;

impl PendingCommand {
    pub fn new() -> Self {
        Self {
            count: None,
            state: PendingCommandState::ReadingCommand,
            pending_operator: None,
        }
    }

    fn effective_count(&self) -> u32 {
        let operator_count = self
            .pending_operator
            .as_ref()
            .and_then(|pending| pending.count)
            .unwrap_or(1);

        operator_count
            .saturating_mul(self.count.unwrap_or(1))
            .min(MAX_COUNT)
    }

    pub fn display_text(&self) -> String {
        let target_count = match self.count {
            Some(count) => count.to_string(),
            None => String::new(),
        };

        let pending_target = match &self.state {
            PendingCommandState::ReadingCommand => "",
            PendingCommandState::AwaitFindTarget { direction, landing } => {
                match (direction, landing) {
                    (FindDirection::Forward, FindLanding::OnTarget) => "f",
                    (FindDirection::Backward, FindLanding::OnTarget) => "F",
                    (FindDirection::Forward, FindLanding::BeforeTarget) => "t",
                    (FindDirection::Backward, FindLanding::BeforeTarget) => "T",
                }
            }
            PendingCommandState::AwaitInnerTextObject => "i",
            PendingCommandState::AwaitGCommand => "g",
            PendingCommandState::AwaitReplaceTarget => "r",
        };

        if let Some(pending) = &self.pending_operator {
            let operator_count =
                pending.count.map(|n| n.to_string()).unwrap_or_default();

            let operator_key = match pending.operator {
                VimOperator::Change => "c",
                VimOperator::Delete => "d",
                VimOperator::Yank => "y",
                VimOperator::Replace(_) => {
                    unreachable!("replacement operators complete immediately")
                }
            };

            format!(
                "{operator_count}{operator_key}{target_count}{pending_target}"
            )
        } else {
            format!("{target_count}{pending_target}")
        }
    }

    pub fn handle_key(&mut self, key: VimKey, mode: Mode) -> VimParseResult {
        let result = self.parse_key(key, mode);

        match (mode, result) {
            (
                Mode::Visual(_),
                VimParseResult::Complete(VimCommand::Move(motion)),
            ) => VimParseResult::Complete(VimCommand::ExtendSelection(motion)),
            (_, result) => result,
        }
    }

    fn parse_key(&mut self, key: VimKey, mode: Mode) -> VimParseResult {
        if key == VimKey(Escape, Plain) {
            let awaiting_target = matches!(
                self.state,
                PendingCommandState::AwaitFindTarget { .. }
                    | PendingCommandState::AwaitReplaceTarget
            );

            *self = Self::new();

            return match mode {
                Mode::Visual(_) if !awaiting_target => {
                    VimParseResult::Complete(VimCommand::ExitVisualMode)
                }
                _ => VimParseResult::Canceled,
            };
        }

        match &self.state {
            PendingCommandState::ReadingCommand => {
                // Detect whether we're extending the current `count` with a
                // digit - if so we can return Pending here since counts are
                // always pending.
                if self.try_extend_count(key) {
                    return VimParseResult::Pending;
                }

                let count = self.effective_count();
                match key {
                    // Works in normal or visual
                    VimKey(Char('$'), Plain) => {
                        self.complete_motion(VimMotion::Line {
                            count,
                            motion: LineMotion::End,
                        })
                    }
                    VimKey(Char('0'), Plain) => {
                        self.complete_motion(VimMotion::Line {
                            count,
                            motion: LineMotion::Start,
                        })
                    }
                    VimKey(Char('b'), Plain) => {
                        self.complete_motion(VimMotion::WordBackward { count })
                    }
                    VimKey(Char('c'), Plain) => {
                        self.handle_operator(VimOperator::Change, mode, count)
                    }
                    VimKey(Char('C'), Plain) if mode.is_visual() => self
                        .complete_selection_operator(
                            VimOperator::Change,
                            SelectionTarget::Linewise,
                        ),
                    VimKey(Char('d'), Plain) => {
                        self.handle_operator(VimOperator::Delete, mode, count)
                    }
                    VimKey(Char('D'), Plain) if mode.is_visual() => self
                        .complete_selection_operator(
                            VimOperator::Delete,
                            SelectionTarget::Linewise,
                        ),
                    VimKey(Char('e'), Plain) => {
                        self.complete_motion(VimMotion::WordEnd { count })
                    }
                    VimKey(Char('f'), Plain) => self.await_find_target(
                        FindDirection::Forward,
                        FindLanding::OnTarget,
                    ),
                    VimKey(Char('F'), Plain) => self.await_find_target(
                        FindDirection::Backward,
                        FindLanding::OnTarget,
                    ),
                    VimKey(Char('h'), Plain) => {
                        self.complete_motion(VimMotion::Line {
                            count,
                            motion: LineMotion::Left,
                        })
                    }
                    VimKey(Char('i'), Plain) => {
                        match (&self.pending_operator, mode) {
                            (None, Mode::Normal) => {
                                self.complete_insert(InsertPlacement::Here)
                            }
                            _ => self.await_inner_text_object(),
                        }
                    }
                    VimKey(Char('j'), Plain) => {
                        self.complete_motion(VimMotion::Line {
                            count,
                            motion: LineMotion::Down,
                        })
                    }
                    VimKey(Char('k'), Plain) => {
                        self.complete_motion(VimMotion::Line {
                            count,
                            motion: LineMotion::Up,
                        })
                    }
                    VimKey(Char('l'), Plain) => {
                        self.complete_motion(VimMotion::Line {
                            count,
                            motion: LineMotion::Right,
                        })
                    }
                    VimKey(Char(ch @ ('p' | 'P')), Plain)
                        if self.pending_operator.is_none() =>
                    {
                        *self = Self::new();

                        let placement = match (mode, ch) {
                            (Mode::Normal, 'p') => PutPlacement::After,
                            (Mode::Normal, 'P') => PutPlacement::Before,
                            (Mode::Visual(_), 'p') => PutPlacement::Selection {
                                preserve_register: false,
                            },
                            (Mode::Visual(_), 'P') => PutPlacement::Selection {
                                preserve_register: true,
                            },
                            (_, _) => unreachable!("can't get here"),
                        };

                        VimParseResult::Complete(VimCommand::Put {
                            placement,
                            count,
                        })
                    }
                    VimKey(Char('r'), Plain)
                        if self.pending_operator.is_none() =>
                    {
                        self.state = PendingCommandState::AwaitReplaceTarget;
                        VimParseResult::Pending
                    }
                    VimKey(Char('t'), Plain) => self.await_find_target(
                        FindDirection::Forward,
                        FindLanding::BeforeTarget,
                    ),
                    VimKey(Char('T'), Plain) => self.await_find_target(
                        FindDirection::Backward,
                        FindLanding::BeforeTarget,
                    ),
                    VimKey(Char('v'), Plain)
                        if self.pending_operator.is_none() =>
                    {
                        *self = Self::new();

                        let command = match mode {
                            Mode::Normal => VimCommand::EnterVisualMode,
                            Mode::Visual(_) => VimCommand::ExitVisualMode,
                            _ => {
                                unreachable!("you can't fire v in insert mode")
                            }
                        };

                        VimParseResult::Complete(command)
                    }
                    VimKey(Char('w'), Plain) => {
                        self.complete_motion(VimMotion::WordForward { count })
                    }
                    VimKey(Char('x'), Plain)
                        if self.pending_operator.is_none() =>
                    {
                        self.complete_char_operator(
                            VimOperator::Delete,
                            mode,
                            count,
                        )
                    }
                    VimKey(Char('y'), Plain) => {
                        self.handle_operator(VimOperator::Yank, mode, count)
                    }

                    // guard against unimplemented visual mode commands
                    _ if mode.is_visual() => {
                        *self = Self::new();
                        VimParseResult::Unsupported
                    }

                    // NORMAL mode commands only:
                    VimKey(Char('a'), Plain)
                        if self.pending_operator.is_none() =>
                    {
                        self.complete_insert(InsertPlacement::After)
                    }
                    VimKey(Char('A'), Plain)
                        if self.pending_operator.is_none() =>
                    {
                        self.complete_insert(InsertPlacement::LineEnd)
                    }
                    VimKey(Char('C'), Plain)
                        if self.pending_operator.is_none() =>
                    {
                        self.handle_operator(VimOperator::Change, mode, count);
                        self.complete_motion(VimMotion::Line {
                            count,
                            motion: LineMotion::End,
                        })
                    }
                    VimKey(Char('D'), Plain)
                        if self.pending_operator.is_none() =>
                    {
                        self.handle_operator(VimOperator::Delete, mode, count);
                        self.complete_motion(VimMotion::Line {
                            count,
                            motion: LineMotion::End,
                        })
                    }
                    VimKey(Char('g'), Plain) => {
                        self.state = PendingCommandState::AwaitGCommand;
                        VimParseResult::Pending
                    }
                    VimKey(Char('G'), Plain)
                        if self.pending_operator.is_none() =>
                    {
                        *self = Self::new();
                        VimParseResult::Unimplemented(
                            UnsupportedCommand::LastLine,
                        )
                    }
                    VimKey(Char('I'), Plain)
                        if self.pending_operator.is_none() =>
                    {
                        self.complete_insert(InsertPlacement::FirstNonblank)
                    }
                    VimKey(Char('o'), Plain)
                        if self.pending_operator.is_none() =>
                    {
                        self.complete_insert(InsertPlacement::Below)
                    }
                    VimKey(Char('O'), Plain)
                        if self.pending_operator.is_none() =>
                    {
                        self.complete_insert(InsertPlacement::Above)
                    }
                    VimKey(Char('r'), Ctrl)
                        if self.pending_operator.is_none() =>
                    {
                        self.complete_history_step(HistoryDirection::Redo)
                    }
                    VimKey(Char('u'), Plain)
                        if self.pending_operator.is_none() =>
                    {
                        self.complete_history_step(HistoryDirection::Undo)
                    }
                    _ => {
                        *self = Self::new();
                        VimParseResult::Unsupported
                    }
                }
            }
            PendingCommandState::AwaitReplaceTarget => {
                let target = match key {
                    VimKey(Char(ch), Plain) if !ch.is_control() => ch,
                    _ => {
                        *self = Self::new();
                        return VimParseResult::Unsupported;
                    }
                };

                self.complete_char_operator(
                    VimOperator::Replace(target),
                    mode,
                    self.effective_count(),
                )
            }
            PendingCommandState::AwaitFindTarget { direction, landing } => {
                let target = match key {
                    VimKey(Char(target), Plain)
                        if target.is_ascii_graphic() || target == ' ' =>
                    {
                        target
                    }
                    _ => {
                        *self = Self::new();
                        return VimParseResult::Unsupported;
                    }
                };

                self.complete_motion(VimMotion::FindCharacter {
                    count: self.effective_count(),
                    direction: *direction,
                    landing: *landing,
                    target,
                })
            }
            PendingCommandState::AwaitGCommand => {
                let result = match key {
                    VimKey(Char('g'), Plain)
                        if self.pending_operator.is_none() =>
                    {
                        VimParseResult::Unimplemented(
                            UnsupportedCommand::FirstLine,
                        )
                    }
                    _ => VimParseResult::Unsupported,
                };
                *self = Self::new();
                result
            }
            PendingCommandState::AwaitInnerTextObject => match key {
                VimKey(Char('`'), Plain) => {
                    let count = self.effective_count();
                    self.complete_motion(VimMotion::InnerQuote {
                        count,
                        object: QuoteTextObject::Backtick,
                    })
                }
                VimKey(Char('\''), Plain) => {
                    let count = self.effective_count();
                    self.complete_motion(VimMotion::InnerQuote {
                        count,
                        object: QuoteTextObject::SingleQuote,
                    })
                }
                VimKey(Char('"'), Plain) => {
                    let count = self.effective_count();
                    self.complete_motion(VimMotion::InnerQuote {
                        count,
                        object: QuoteTextObject::DoubleQuote,
                    })
                }
                VimKey(Char('w'), Plain) => {
                    let count = self.effective_count();
                    self.complete_motion(VimMotion::InnerWord { count })
                }
                _ => {
                    *self = Self::new();
                    VimParseResult::Unsupported
                }
            },
        }
    }

    fn complete_char_operator(
        &mut self,
        operator: VimOperator,
        mode: Mode,
        count: u32,
    ) -> VimParseResult {
        let result = self.handle_operator(operator, mode, count);

        match result {
            VimParseResult::Pending => {
                self.complete_motion(VimMotion::CharsUnderCursor { count })
            }
            result => result,
        }
    }

    fn complete_insert(
        &mut self,
        placement: InsertPlacement,
    ) -> VimParseResult {
        *self = Self::new();

        VimParseResult::Complete(VimCommand::EnterInsertMode(placement))
    }

    fn complete_history_step(
        &mut self,
        direction: HistoryDirection,
    ) -> VimParseResult {
        *self = Self::new();

        VimParseResult::Complete(VimCommand::HistoryStep(direction))
    }

    fn await_find_target(
        &mut self,
        direction: FindDirection,
        landing: FindLanding,
    ) -> VimParseResult {
        self.state =
            PendingCommandState::AwaitFindTarget { direction, landing };
        VimParseResult::Pending
    }

    fn await_inner_text_object(&mut self) -> VimParseResult {
        self.state = PendingCommandState::AwaitInnerTextObject;
        VimParseResult::Pending
    }

    fn handle_operator(
        &mut self,
        operator: VimOperator,
        mode: Mode,
        count: u32,
    ) -> VimParseResult {
        if mode.is_visual() {
            return self.complete_selection_operator(
                operator,
                SelectionTarget::Characterwise,
            );
        }

        if let Some(pending) = &self.pending_operator {
            if pending.operator == operator {
                return self.complete_motion(VimMotion::CurrentLines { count });
            }

            *self = Self::new();
            return VimParseResult::Unsupported;
        }

        self.pending_operator = Some(PendingOperator {
            operator,
            // Move the accumulated count into this pending operator, so we can
            // build an (optional) separate count for the target/motion
            // afterwards.
            count: self.count.take(),
        });
        VimParseResult::Pending
    }

    fn complete_selection_operator(
        &mut self,
        operator: VimOperator,
        target: SelectionTarget,
    ) -> VimParseResult {
        *self = Self::new();

        VimParseResult::Complete(VimCommand::Operate {
            operator,
            target: OperatorTarget::Selection(target),
        })
    }

    fn complete_motion(&mut self, motion: VimMotion) -> VimParseResult {
        let operator =
            self.pending_operator.take().map(|pending| pending.operator);
        *self = Self::new();

        match operator {
            None => VimParseResult::Complete(VimCommand::Move(motion)),
            Some(operator) => VimParseResult::Complete(VimCommand::Operate {
                operator,
                target: OperatorTarget::Motion(motion),
            }),
        }
    }

    fn try_extend_count(&mut self, key: VimKey) -> bool {
        let VimKey(Char(digit @ '0'..='9'), Plain) = key else {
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

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum VimOperator {
    Change,
    Delete,
    Replace(char),
    Yank,
}

/// A motion that can move the caret or supply a range to an operator.
#[derive(Copy, Clone, Debug)]
pub(crate) enum VimMotion {
    // dd, cc, yy
    CurrentLines {
        count: u32,
    },
    // b
    WordBackward {
        count: u32,
    },
    // e
    WordEnd {
        count: u32,
    },
    // f/F, t/T
    FindCharacter {
        count: u32,
        direction: FindDirection,
        landing: FindLanding,
        target: char,
    },
    // w
    WordForward {
        count: u32,
    },
    Line {
        count: u32,
        motion: LineMotion,
    },
    InnerQuote {
        object: QuoteTextObject,
        count: u32,
    },
    InnerWord {
        count: u32,
    },
    CharsUnderCursor {
        count: u32,
    },
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum SelectionTarget {
    Characterwise,
    Linewise,
}

/// How to determine the range an operator acts on.
#[derive(Copy, Clone, Debug)]
pub(crate) enum OperatorTarget {
    Motion(VimMotion),
    Selection(SelectionTarget),
}

impl OperatorTarget {
    /// On an empty line, `c$` and `c0` both enter Insert without deleting text.
    /// Neovim writes an empty string to the register for `c$` and `ciw`, but
    /// keeps the previous value for `c0` and `ch`.
    pub(crate) fn writes_register_on_empty_change(&self) -> bool {
        matches!(
            self,
            OperatorTarget::Motion(
                VimMotion::InnerWord { count: 1 }
                    | VimMotion::Line {
                        motion: LineMotion::End,
                        count: 1,
                    },
            )
        )
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum PutPlacement {
    Before,
    After,
    Selection { preserve_register: bool },
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum InsertPlacement {
    After,         // a
    FirstNonblank, // I
    Here,          // i
    LineEnd,       // A
    Above,         // O
    Below,         // o
}

/// A complete Vim editing intent.
#[derive(Copy, Clone, Debug)]
pub(crate) enum VimCommand {
    EnterInsertMode(InsertPlacement),
    EnterVisualMode,
    ExitVisualMode,

    /// Move the caret in NORMAL mode using a motion without an operator.
    Move(VimMotion),

    /// Extend the VISUAL selection using a motion
    ExtendSelection(VimMotion),

    Operate {
        operator: VimOperator,
        target: OperatorTarget,
    },

    HistoryStep(HistoryDirection),

    Put {
        placement: PutPlacement,
        count: u32,
    },
}

impl VimCommand {
    /// Returns true if this command is a vertical linewise motion.
    pub(crate) fn is_vertical_motion(&self) -> bool {
        let motion = match self {
            VimCommand::Move(motion) | VimCommand::ExtendSelection(motion) => {
                motion
            }
            _ => return false,
        };

        // Only when we move with j or k
        matches!(
            motion,
            VimMotion::Line {
                motion: LineMotion::Up | LineMotion::Down,
                ..
            }
        )
    }

    pub(crate) fn preferred_column(
        &self,
        current_preference: Option<PreferredColumn>,
    ) -> Option<PreferredColumn> {
        if self.is_vertical_motion() {
            return current_preference;
        }

        match self {
            Self::Move(motion) | Self::ExtendSelection(motion)
                if matches!(
                    motion,
                    VimMotion::Line {
                        motion: LineMotion::End,
                        ..
                    }
                ) =>
            {
                Some(PreferredColumn::EndOfLine)
            }
            Self::EnterVisualMode
            | Self::Operate {
                operator: VimOperator::Delete,
                ..
            } => current_preference,
            _ => None,
        }
    }
}

#[derive(Debug)]
pub(crate) enum VimParseResult {
    /// More input is needed to complete this cmd
    Pending,

    /// Input is complete, pending input can be cleared & this command can fire
    Complete(VimCommand),

    /// Unfinished command input was canceled
    Canceled,

    /// A recognized command that can be named in a user-facing warning.
    Unimplemented(UnsupportedCommand),

    /// Input is unsupported. We can clear the unfinished command
    Unsupported,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain_char(character: char) -> VimKey {
        VimKey(Char(character), Plain)
    }

    mod handle_key {
        use super::*;
        use crate::field_session::test_support::visual_mode;

        #[test]
        fn replace_uses_the_count_and_takes_the_next_character_literally() {
            for (prefix, ch, expected_count) in [
                ("r", 'x', 1),
                ("3r", 'x', 3),
                ("r", 'r', 1),
                ("r", '0', 1),
                ("r", ' ', 1),
                ("r", '😀', 1),
            ] {
                let mut pending = PendingCommand::new();
                for key in prefix.chars() {
                    assert!(matches!(
                        pending.handle_key(plain_char(key), Mode::Normal),
                        VimParseResult::Pending
                    ));
                }
                assert_eq!(pending.display_text(), prefix);

                let result = pending.handle_key(plain_char(ch), Mode::Normal);

                let VimParseResult::Complete(VimCommand::Operate {
                    operator: VimOperator::Replace(replacement),
                    target:
                        OperatorTarget::Motion(VimMotion::CharsUnderCursor {
                            count,
                        }),
                }) = result
                else {
                    panic!("unexpected result for {prefix}{ch}: {result:?}");
                };
                assert_eq!((replacement, count), (ch, expected_count));
                assert!(pending.display_text().is_empty());
            }
        }

        #[test]
        fn visual_replace_targets_the_selection_even_with_a_count() {
            for mode in [visual_mode(1, 4), visual_mode(4, 1)] {
                let mut pending = PendingCommand::new();
                pending.handle_key(plain_char('2'), mode);
                pending.handle_key(plain_char('r'), mode);
                assert_eq!(pending.display_text(), "2r");

                let result = pending.handle_key(plain_char('x'), mode);

                assert!(matches!(
                    result,
                    VimParseResult::Complete(VimCommand::Operate {
                        operator: VimOperator::Replace('x'),
                        target: OperatorTarget::Selection(
                            SelectionTarget::Characterwise
                        ),
                    })
                ));
                assert!(pending.display_text().is_empty());
            }
        }

        #[test]
        fn escape_cancels_replace_and_clears_the_count() {
            let mut pending = PendingCommand::new();
            pending.handle_key(plain_char('3'), Mode::Normal);
            pending.handle_key(plain_char('r'), Mode::Normal);

            let result =
                pending.handle_key(VimKey(Escape, Plain), Mode::Normal);

            assert!(matches!(result, VimParseResult::Canceled));
            assert!(pending.display_text().is_empty());
            assert_eq!(pending.effective_count(), 1);
        }

        #[test]
        fn unsupported_replace_targets_clear_pending_input() {
            for key in [plain_char('\n'), VimKey(Char('x'), Ctrl)] {
                let mut pending = PendingCommand::new();
                pending.handle_key(plain_char('r'), Mode::Normal);

                let result = pending.handle_key(key, Mode::Normal);

                assert!(matches!(result, VimParseResult::Unsupported));
                assert!(pending.display_text().is_empty());
            }
        }

        #[test]
        fn ctrl_keys_do_not_extend_counts_or_cancel_like_plain_escape() {
            for key in [Char('3'), Escape] {
                let mut pending = PendingCommand::new();
                pending.handle_key(plain_char('2'), Mode::Normal);

                let result =
                    pending.handle_key(VimKey(key, Ctrl), Mode::Normal);

                assert!(matches!(result, VimParseResult::Unsupported));
                assert!(pending.display_text().is_empty());
            }
        }

        #[test]
        fn yank_accepts_separate_operator_and_motion_counts() {
            let mut pending = PendingCommand::new();
            for key in "2y2".chars() {
                assert!(matches!(
                    pending.handle_key(plain_char(key), Mode::Normal),
                    VimParseResult::Pending
                ));
            }
            assert_eq!(pending.display_text(), "2y2");
            assert_eq!(pending.effective_count(), 4);

            let result = pending.handle_key(plain_char('y'), Mode::Normal);

            assert!(matches!(
                result,
                VimParseResult::Complete(VimCommand::Operate {
                    operator: VimOperator::Yank,
                    target: OperatorTarget::Motion(VimMotion::CurrentLines {
                        count: 4
                    }),
                })
            ));
            assert!(pending.display_text().is_empty());
        }

        #[test]
        fn unsupported_operator_targets_are_consumed_as_one_command() {
            for (prefix, last) in [
                ("yg", 'g'),
                ("dg", 'g'),
                ("cg", 'g'),
                ("y", 'v'),
                ("d", 'v'),
                ("c", 'v'),
                ("2d3", 'v'),
                ("d", 'r'),
                ("c", 'r'),
                ("y", 'r'),
                ("d", 'a'),
                ("c", 'A'),
                ("c", 'C'),
                ("d", 'D'),
                ("y", 'I'),
                ("d", 'o'),
                ("c", 'O'),
            ] {
                let mut pending = PendingCommand::new();
                for key in prefix.chars() {
                    assert!(
                        matches!(
                            pending.handle_key(plain_char(key), Mode::Normal),
                            VimParseResult::Pending
                        ),
                        "{prefix}{last}"
                    );
                }
                assert_eq!(pending.display_text(), prefix);

                let result = pending.handle_key(plain_char(last), Mode::Normal);

                assert!(
                    matches!(result, VimParseResult::Unsupported),
                    "{prefix}{last}"
                );
                assert!(pending.display_text().is_empty());
            }
        }

        #[test]
        fn double_quote_completes_the_pending_inner_quote_operator() {
            for (prefix, expected_operator, expected_count) in [
                ("di", VimOperator::Delete, 1),
                ("ci", VimOperator::Change, 1),
                ("2d3i", VimOperator::Delete, 6),
                ("c4i", VimOperator::Change, 4),
            ] {
                let mut pending = PendingCommand::new();
                for key in prefix.chars() {
                    assert!(matches!(
                        pending.handle_key(plain_char(key), Mode::Normal),
                        VimParseResult::Pending
                    ));
                }
                assert_eq!(pending.display_text(), prefix);

                let result = pending.handle_key(plain_char('"'), Mode::Normal);

                let VimParseResult::Complete(VimCommand::Operate {
                    operator,
                    target:
                        OperatorTarget::Motion(VimMotion::InnerQuote {
                            object,
                            count,
                        }),
                }) = result
                else {
                    panic!(
                        "expected an inner quote operator for {prefix}\", got {result:?}"
                    );
                };
                assert_eq!(
                    (operator, object, count),
                    (
                        expected_operator,
                        QuoteTextObject::DoubleQuote,
                        expected_count
                    )
                );
                assert!(pending.display_text().is_empty());
            }
        }

        #[test]
        fn single_quote_completes_delete_with_inner_quote_motion() {
            let mut pending = PendingCommand::new();
            pending.handle_key(plain_char('d'), Mode::Normal);
            pending.handle_key(plain_char('i'), Mode::Normal);

            let result = pending.handle_key(plain_char('\''), Mode::Normal);

            assert!(matches!(
                result,
                VimParseResult::Complete(VimCommand::Operate {
                    operator: VimOperator::Delete,
                    target: OperatorTarget::Motion(VimMotion::InnerQuote {
                        object: QuoteTextObject::SingleQuote,
                        count: 1,
                    }),
                })
            ));
            assert!(pending.display_text().is_empty());
        }

        #[test]
        fn cw_completes_change_with_word_forward_motion() {
            let mut pending = PendingCommand::new();
            let prefix = pending.handle_key(plain_char('c'), Mode::Normal);

            assert!(matches!(prefix, VimParseResult::Pending));
            assert_eq!(pending.display_text(), "c");

            let result = pending.handle_key(plain_char('w'), Mode::Normal);
            assert!(matches!(
                result,
                VimParseResult::Complete(VimCommand::Operate {
                    operator: VimOperator::Change,
                    target: OperatorTarget::Motion(VimMotion::WordForward {
                        count: 1
                    }),
                })
            ));
        }

        #[test]
        fn dw_combines_operator_and_motion_counts() {
            for (prefix, expected_count) in [
                ("d", 1),
                ("1d", 1),
                ("d1", 1),
                ("1d1", 1),
                ("20d", 20),
                ("d20", 20),
                ("2d2", 4),
                ("20d2", 40),
                ("2d20", 40),
                ("12d34", 408),
                ("101d102", 10_302),
                ("100d20", 2_000),
                ("100000d100000", MAX_COUNT),
            ] {
                let mut pending = PendingCommand::new();
                for key in prefix.chars() {
                    let result =
                        pending.handle_key(plain_char(key), Mode::Normal);
                    assert!(
                        matches!(result, VimParseResult::Pending),
                        "expected {prefix}w to stay pending after {key}, but got {result:?}"
                    );
                }

                let result = pending.handle_key(plain_char('w'), Mode::Normal);

                assert!(
                    matches!(
                        result,
                        VimParseResult::Complete(VimCommand::Operate {
                            operator: VimOperator::Delete,
                            target: OperatorTarget::Motion(
                                VimMotion::WordForward { count }
                            ),
                        }) if count == expected_count
                    ),
                    "expected {prefix}w to delete with count {expected_count}, but got {result:?}"
                );
                assert_eq!(pending.display_text(), "", "after {prefix}w");
            }
        }

        #[test]
        fn dw_displays_operator_and_motion_counts_in_typed_order() {
            for prefix in ["d", "1d", "d1", "1d1", "d20", "20d", "20d102"] {
                let mut pending = PendingCommand::new();
                let mut typed = String::new();

                for key in prefix.chars() {
                    typed.push(key);
                    let result =
                        pending.handle_key(plain_char(key), Mode::Normal);

                    assert!(
                        matches!(result, VimParseResult::Pending),
                        "expected {typed} to stay pending, but got {result:?}"
                    );
                    assert_eq!(
                        pending.display_text(),
                        typed,
                        "after typing {typed}"
                    );
                }
            }
        }

        #[test]
        fn cc_completes_change_with_current_lines_motion() {
            let mut pending = PendingCommand::new();
            let prefix = pending.handle_key(plain_char('c'), Mode::Normal);

            assert!(matches!(prefix, VimParseResult::Pending));
            assert_eq!(pending.display_text(), "c");

            let result = pending.handle_key(plain_char('c'), Mode::Normal);
            assert!(matches!(
                result,
                VimParseResult::Complete(VimCommand::Operate {
                    operator: VimOperator::Change,
                    target: OperatorTarget::Motion(VimMotion::CurrentLines {
                        count: 1
                    }),
                })
            ));

            assert!(pending.display_text().is_empty());
        }

        #[test]
        fn counted_cc_completes_change_with_current_lines_motion() {
            let mut pending = PendingCommand::new();
            let count = pending.handle_key(plain_char('9'), Mode::Normal);
            assert!(matches!(count, VimParseResult::Pending));
            assert_eq!(pending.display_text(), "9");

            let prefix = pending.handle_key(plain_char('c'), Mode::Normal);

            assert!(matches!(prefix, VimParseResult::Pending));
            assert_eq!(pending.display_text(), "9c");

            let result = pending.handle_key(plain_char('c'), Mode::Normal);
            assert!(matches!(
                result,
                VimParseResult::Complete(VimCommand::Operate {
                    operator: VimOperator::Change,
                    target: OperatorTarget::Motion(VimMotion::CurrentLines {
                        count: 9
                    }),
                })
            ));

            assert!(pending.display_text().is_empty());
        }

        #[test]
        fn dd_completes_delete_with_current_lines_motion() {
            let mut pending = PendingCommand::new();
            let prefix = pending.handle_key(plain_char('d'), Mode::Normal);

            assert!(matches!(prefix, VimParseResult::Pending));
            assert_eq!(pending.display_text(), "d");

            let result = pending.handle_key(plain_char('d'), Mode::Normal);
            assert!(matches!(
                result,
                VimParseResult::Complete(VimCommand::Operate {
                    operator: VimOperator::Delete,
                    target: OperatorTarget::Motion(VimMotion::CurrentLines {
                        count: 1
                    }),
                })
            ));

            assert!(pending.display_text().is_empty());
        }

        #[test]
        fn counted_dd_completes_delete_with_current_lines_motion() {
            let mut pending = PendingCommand::new();
            let count = pending.handle_key(plain_char('2'), Mode::Normal);
            assert!(matches!(count, VimParseResult::Pending));
            assert_eq!(pending.display_text(), "2");

            let prefix = pending.handle_key(plain_char('d'), Mode::Normal);

            assert!(matches!(prefix, VimParseResult::Pending));
            assert_eq!(pending.display_text(), "2d");

            pending.handle_key(plain_char('3'), Mode::Normal);
            let result = pending.handle_key(plain_char('d'), Mode::Normal);
            assert!(matches!(
                result,
                VimParseResult::Complete(VimCommand::Operate {
                    operator: VimOperator::Delete,
                    target: OperatorTarget::Motion(VimMotion::CurrentLines {
                        count: 6
                    }),
                })
            ));

            assert!(pending.display_text().is_empty());
        }

        #[test]
        fn mixed_operators_clear_both_counts_and_the_pending_operator() {
            for (first, second) in [('d', 'c'), ('c', 'd')] {
                let mut pending = PendingCommand::new();
                for key in ['2', first, '3'] {
                    pending.handle_key(plain_char(key), Mode::Normal);
                }

                let result =
                    pending.handle_key(plain_char(second), Mode::Normal);

                assert!(matches!(result, VimParseResult::Unsupported));
                assert!(pending.display_text().is_empty());
                assert!(matches!(
                    pending.handle_key(plain_char('w'), Mode::Normal),
                    VimParseResult::Complete(VimCommand::Move(
                        VimMotion::WordForward { count: 1 }
                    ))
                ));
            }
        }

        #[test]
        fn counted_e_completes_a_word_end_motion() {
            let mut pending = PendingCommand::new();

            let prefix = pending.handle_key(plain_char('2'), Mode::Normal);
            assert!(matches!(prefix, VimParseResult::Pending));

            let result = pending.handle_key(plain_char('e'), Mode::Normal);

            assert!(matches!(
                result,
                VimParseResult::Complete(VimCommand::Move(
                    VimMotion::WordEnd { count: 2 }
                ))
            ));
            assert!(pending.display_text().is_empty());
        }

        #[test]
        fn plain_b_uses_count_one_after_a_counted_b() {
            let mut pending = PendingCommand::new();

            let prefix = pending.handle_key(plain_char('3'), Mode::Normal);
            assert!(matches!(prefix, VimParseResult::Pending));

            for expected in [3, 1] {
                let result = pending.handle_key(plain_char('b'), Mode::Normal);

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
        fn idle_u_completes_undo() {
            let mut pending = PendingCommand::new();

            let result = pending.handle_key(plain_char('u'), Mode::Normal);

            assert!(matches!(
                result,
                VimParseResult::Complete(VimCommand::HistoryStep(
                    HistoryDirection::Undo
                ))
            ));
            assert!(pending.display_text().is_empty());
        }

        #[test]
        fn idle_ctrl_r_completes_redo() {
            let mut pending = PendingCommand::new();

            let result =
                pending.handle_key(VimKey(Char('r'), Ctrl), Mode::Normal);

            assert!(matches!(
                result,
                VimParseResult::Complete(VimCommand::HistoryStep(
                    HistoryDirection::Redo
                ))
            ));
            assert!(pending.display_text().is_empty());
        }

        #[test]
        fn plain_r_and_ctrl_shift_r_do_not_step_history() {
            for key in [plain_char('r'), VimKey(Char('R'), Ctrl)] {
                let mut pending = PendingCommand::new();

                let result = pending.handle_key(key, Mode::Normal);

                assert!(!matches!(
                    result,
                    VimParseResult::Complete(VimCommand::HistoryStep(_))
                ));
            }
        }

        #[test]
        fn ctrl_r_clears_an_unfinished_command_without_redoing() {
            for prefix in ["d", "c", "y", "2d3", "di", "g", "f"] {
                let mut pending = PendingCommand::new();
                for key in prefix.chars() {
                    assert!(matches!(
                        pending.handle_key(plain_char(key), Mode::Normal),
                        VimParseResult::Pending
                    ));
                }

                let result =
                    pending.handle_key(VimKey(Char('r'), Ctrl), Mode::Normal);

                assert!(
                    matches!(result, VimParseResult::Unsupported),
                    "{prefix}<C-r> returned {result:?}"
                );
                assert!(pending.display_text().is_empty());

                let next = pending.handle_key(plain_char('w'), Mode::Normal);

                assert!(matches!(
                    next,
                    VimParseResult::Complete(VimCommand::Move(
                        VimMotion::WordForward { count: 1 }
                    ))
                ));
            }
        }

        #[test]
        fn u_after_an_operator_clears_the_prefix_without_undoing() {
            for prefix in ["d", "c", "2d3", "c2"] {
                let mut pending = PendingCommand::new();
                for key in prefix.chars() {
                    assert!(matches!(
                        pending.handle_key(plain_char(key), Mode::Normal),
                        VimParseResult::Pending
                    ));
                }

                let result = pending.handle_key(plain_char('u'), Mode::Normal);

                assert!(
                    matches!(result, VimParseResult::Unsupported),
                    "{prefix}u returned {result:?}"
                );
                assert!(pending.display_text().is_empty());

                let next = pending.handle_key(plain_char('w'), Mode::Normal);

                assert!(matches!(
                    next,
                    VimParseResult::Complete(VimCommand::Move(
                        VimMotion::WordForward { count: 1 }
                    ))
                ));
            }
        }

        #[test]
        fn normal_insert_commands_select_their_placement() {
            for (key, expected) in [
                ('a', InsertPlacement::After),
                ('A', InsertPlacement::LineEnd),
                ('i', InsertPlacement::Here),
                ('I', InsertPlacement::FirstNonblank),
                ('o', InsertPlacement::Below),
                ('O', InsertPlacement::Above),
            ] {
                let mut pending = PendingCommand::new();

                let result = pending.handle_key(plain_char(key), Mode::Normal);

                assert!(
                    matches!(
                        result,
                        VimParseResult::Complete(VimCommand::EnterInsertMode(
                            placement
                        )) if placement == expected
                    ),
                    "{key} returned {result:?}"
                );
                assert!(pending.display_text().is_empty());
            }
        }

        #[test]
        fn v_completes_enter_visual_mode_and_clears_the_count() {
            for prefix in ["", "3"] {
                let mut pending = PendingCommand::new();
                for key in prefix.chars() {
                    assert!(matches!(
                        pending.handle_key(plain_char(key), Mode::Normal),
                        VimParseResult::Pending
                    ));
                }

                let result = pending.handle_key(plain_char('v'), Mode::Normal);

                assert!(matches!(
                    result,
                    VimParseResult::Complete(VimCommand::EnterVisualMode)
                ));
                assert!(pending.display_text().is_empty());

                let next = pending.handle_key(plain_char('w'), Mode::Normal);

                assert!(matches!(
                    next,
                    VimParseResult::Complete(VimCommand::Move(
                        VimMotion::WordForward { count: 1 }
                    ))
                ));
            }
        }

        #[test]
        fn uppercase_v_and_ctrl_v_do_not_enter_characterwise_visual_mode() {
            for key in [plain_char('V'), VimKey(Char('v'), Ctrl)] {
                let mut pending = PendingCommand::new();

                let result = pending.handle_key(key, Mode::Normal);

                assert!(!matches!(
                    result,
                    VimParseResult::Complete(VimCommand::EnterVisualMode)
                ));
            }
        }

        #[test]
        fn i_after_find_is_a_target_not_a_mode_change() {
            for (key, expected_direction, expected_landing) in [
                ('f', FindDirection::Forward, FindLanding::OnTarget),
                ('F', FindDirection::Backward, FindLanding::OnTarget),
                ('t', FindDirection::Forward, FindLanding::BeforeTarget),
                ('T', FindDirection::Backward, FindLanding::BeforeTarget),
            ] {
                let mut pending = PendingCommand::new();
                assert!(matches!(
                    pending.handle_key(plain_char(key), Mode::Normal),
                    VimParseResult::Pending
                ));

                assert_eq!(pending.display_text(), key.to_string());

                let result = pending.handle_key(plain_char('i'), Mode::Normal);

                assert!(matches!(
                    result,
                    VimParseResult::Complete(VimCommand::Move(
                        VimMotion::FindCharacter {
                            count: 1,
                            direction,
                            landing,
                            target: 'i',
                        }
                    )) if direction == expected_direction && landing == expected_landing
                ));
                assert!(pending.display_text().is_empty());
            }
        }

        #[test]
        fn counted_till_motions_complete_pending_operators() {
            for (prefix, expected_operator, expected_direction) in [
                ("2d3t", VimOperator::Delete, FindDirection::Forward),
                ("2c3T", VimOperator::Change, FindDirection::Backward),
            ] {
                let mut pending = PendingCommand::new();
                for key in prefix.chars() {
                    assert!(matches!(
                        pending.handle_key(plain_char(key), Mode::Normal),
                        VimParseResult::Pending
                    ));
                }
                assert_eq!(pending.display_text(), prefix);

                let result = pending.handle_key(plain_char(','), Mode::Normal);

                assert!(matches!(
                    result,
                    VimParseResult::Complete(VimCommand::Operate {
                        operator,
                        target: OperatorTarget::Motion(
                            VimMotion::FindCharacter {
                                count: 6,
                                direction,
                                landing: FindLanding::BeforeTarget,
                                target: ',',
                            }
                        ),
                    }) if operator == expected_operator && direction == expected_direction
                ));
                assert!(pending.display_text().is_empty());
            }
        }

        #[test]
        fn completes_backward_find_with_multidigit_count_including_zero() {
            let mut pending = PendingCommand::new();
            for character in "20F".chars() {
                assert!(matches!(
                    pending.handle_key(plain_char(character), Mode::Normal),
                    VimParseResult::Pending
                ));
            }
            assert_eq!(pending.display_text(), "20F");
            assert!(matches!(
                pending.handle_key(plain_char('e'), Mode::Normal),
                VimParseResult::Complete(VimCommand::Move(
                    VimMotion::FindCharacter {
                        count: 20,
                        direction: FindDirection::Backward,
                        landing: FindLanding::OnTarget,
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
                    pending.handle_key(plain_char('9'), Mode::Normal),
                    VimParseResult::Pending
                ));
                assert!(pending.display_text().len() <= 9);
            }
            assert_eq!(pending.display_text(), "999999999");
            // Even a zero after saturation must remain part of the count.
            assert!(matches!(
                pending.handle_key(plain_char('0'), Mode::Normal),
                VimParseResult::Pending
            ));
            assert_eq!(pending.display_text(), "999999999");
            assert!(matches!(
                pending.handle_key(plain_char('f'), Mode::Normal),
                VimParseResult::Pending
            ));
            assert_eq!(pending.display_text(), "999999999f");
            assert!(matches!(
                pending.handle_key(plain_char('e'), Mode::Normal),
                VimParseResult::Complete(VimCommand::Move(
                    VimMotion::FindCharacter {
                        count: 999_999_999,
                        direction: FindDirection::Forward,
                        landing: FindLanding::OnTarget,
                        target: 'e',
                    }
                ))
            ));
            assert_eq!(pending.display_text(), "");
        }

        #[test]
        fn line_end_shortcuts_apply_the_count_once() {
            for (prefix, key, expected_operator, expected_count) in [
                ("", 'C', VimOperator::Change, 1),
                ("", 'D', VimOperator::Delete, 1),
                ("2", 'C', VimOperator::Change, 2),
                ("2", 'D', VimOperator::Delete, 2),
                ("2c2", '$', VimOperator::Change, 4),
                ("2d2", '$', VimOperator::Delete, 4),
            ] {
                let mut pending = PendingCommand::new();
                for ch in prefix.chars() {
                    assert!(matches!(
                        pending.handle_key(plain_char(ch), Mode::Normal),
                        VimParseResult::Pending
                    ));
                }

                let result = pending.handle_key(plain_char(key), Mode::Normal);

                let VimParseResult::Complete(VimCommand::Operate {
                    operator,
                    target:
                        OperatorTarget::Motion(VimMotion::Line {
                            motion: LineMotion::End,
                            count,
                        }),
                }) = result
                else {
                    panic!("unexpected result for {prefix}{key}: {result:?}");
                };
                assert_eq!(
                    (operator, count),
                    (expected_operator, expected_count)
                );
                assert!(pending.display_text().is_empty());
                assert_eq!(pending.effective_count(), 1);
            }
        }

        #[test]
        fn delete_accepts_left_and_line_end_as_motion_targets() {
            for (key, expected) in
                [('h', LineMotion::Left), ('$', LineMotion::End)]
            {
                let mut pending = PendingCommand::new();
                let prefix = pending.handle_key(plain_char('d'), Mode::Normal);
                assert!(
                    matches!(prefix, VimParseResult::Pending),
                    "expected pending delete, but got {prefix:?}"
                );

                let result = pending.handle_key(plain_char(key), Mode::Normal);

                assert!(
                    matches!(
                        result,
                        VimParseResult::Complete(VimCommand::Operate {
                            operator: VimOperator::Delete,
                            target: OperatorTarget::Motion(VimMotion::Line {
                                motion,
                                count: 1,
                            }),
                        }) if motion == expected
                    ),
                    "expected d{key} to delete with {expected:?}, but got {result:?}"
                );
                assert_eq!(pending.display_text(), "");
            }
        }

        #[test]
        fn d0_completes_delete_to_line_start() {
            let mut pending = PendingCommand::new();
            let prefix = pending.handle_key(plain_char('d'), Mode::Normal);
            assert!(matches!(prefix, VimParseResult::Pending));

            let result = pending.handle_key(plain_char('0'), Mode::Normal);

            assert!(matches!(
                result,
                VimParseResult::Complete(VimCommand::Operate {
                    operator: VimOperator::Delete,
                    target: OperatorTarget::Motion(VimMotion::Line {
                        motion: LineMotion::Start,
                        count: 1,
                    }),
                })
            ));
            assert_eq!(pending.display_text(), "");
        }

        #[test]
        fn zero_extends_the_count_before_a_right_motion() {
            let mut pending = PendingCommand::new();
            for digit in ['1', '0'] {
                let prefix =
                    pending.handle_key(plain_char(digit), Mode::Normal);
                assert!(
                    matches!(prefix, VimParseResult::Pending),
                    "expected Pending after {digit}, but got {prefix:?}"
                );
            }
            assert_eq!(pending.display_text(), "10");

            let result = pending.handle_key(plain_char('l'), Mode::Normal);

            assert!(
                matches!(
                    result,
                    VimParseResult::Complete(VimCommand::Move(
                        VimMotion::Line {
                            motion: LineMotion::Right,
                            count: 10,
                        }
                    ))
                ),
                "expected 10l to move right with count 10, but got {result:?}"
            );
            assert_eq!(pending.display_text(), "");
        }

        #[test]
        fn leading_zero_completes_line_start() {
            let mut pending = PendingCommand::new();

            assert!(matches!(
                pending.handle_key(plain_char('0'), Mode::Normal),
                VimParseResult::Complete(VimCommand::Move(VimMotion::Line {
                    count: 1,
                    motion: LineMotion::Start,
                }))
            ));

            assert_eq!(pending.display_text(), "");
        }

        #[test]
        fn unsupported_input_clears_prefix_and_count() {
            for (prefix, unsupported) in [
                ("3", '?'),
                ("3f", 'é'),
                ("3F", '\n'),
                ("3t", 'é'),
                ("3T", '\n'),
            ] {
                let mut pending = PendingCommand::new();
                for character in prefix.chars() {
                    assert!(matches!(
                        pending.handle_key(plain_char(character), Mode::Normal),
                        VimParseResult::Pending
                    ));
                }
                assert!(matches!(
                    pending.handle_key(plain_char(unsupported), Mode::Normal),
                    VimParseResult::Unsupported
                ));
                assert_eq!(pending.display_text(), "");

                pending.handle_key(plain_char('f'), Mode::Normal);
                assert_eq!(pending.display_text(), "f");
                assert!(matches!(
                    pending.handle_key(plain_char('e'), Mode::Normal),
                    VimParseResult::Complete(VimCommand::Move(
                        VimMotion::FindCharacter {
                            count: 1,
                            direction: FindDirection::Forward,
                            landing: FindLanding::OnTarget,
                            target: 'e',
                        }
                    ))
                ));
            }
        }

        #[test]
        fn accepts_space_and_command_letters_as_find_targets() {
            for target in [
                ' ', 'a', 'A', 'C', 'D', 'f', 'F', 'i', 'I', 'o', 'O', 'r',
                'u', 'v', 'w',
            ] {
                let mut pending = PendingCommand::new();
                pending.handle_key(plain_char('f'), Mode::Normal);
                assert!(matches!(
                    pending.handle_key(plain_char(target), Mode::Normal),
                    VimParseResult::Complete(VimCommand::Move(
                        VimMotion::FindCharacter {
                            count: 1,
                            direction: FindDirection::Forward,
                            landing: FindLanding::OnTarget,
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
                        pending.handle_key(plain_char(character), Mode::Normal),
                        VimParseResult::Pending
                    ));
                }
                assert_eq!(pending.display_text(), prefix);
                assert!(matches!(
                    pending.handle_key(plain_char('e'), Mode::Normal),
                    VimParseResult::Complete(VimCommand::Move(
                        VimMotion::FindCharacter {
                            count: 1,
                            landing: FindLanding::OnTarget,
                            ..
                        }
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
                    pending.handle_key(plain_char(character), Mode::Normal),
                    VimParseResult::Pending
                ));
            }
            assert_eq!(pending.display_text(), "3f");

            assert!(matches!(
                pending.handle_key(VimKey(Escape, Plain), Mode::Normal),
                VimParseResult::Canceled
            ));
            assert_eq!(pending.display_text(), "");

            assert!(matches!(
                pending.handle_key(plain_char('f'), Mode::Normal),
                VimParseResult::Pending
            ));
            assert_eq!(pending.display_text(), "f");
            assert!(matches!(
                pending.handle_key(plain_char('e'), Mode::Normal),
                VimParseResult::Complete(VimCommand::Move(
                    VimMotion::FindCharacter {
                        count: 1,
                        direction: FindDirection::Forward,
                        landing: FindLanding::OnTarget,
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
                pending.handle_key(plain_char('3'), Mode::Normal),
                VimParseResult::Pending
            ));
            assert_eq!(pending.display_text(), "3");

            assert!(matches!(
                pending.handle_key(plain_char('f'), Mode::Normal),
                VimParseResult::Pending
            ));
            assert_eq!(pending.display_text(), "3f");

            assert!(matches!(
                pending.handle_key(plain_char('2'), Mode::Normal),
                VimParseResult::Complete(VimCommand::Move(
                    VimMotion::FindCharacter {
                        count: 3,
                        direction: FindDirection::Forward,
                        landing: FindLanding::OnTarget,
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
                pending.handle_key(plain_char('f'), Mode::Normal),
                VimParseResult::Pending
            ));
            assert_eq!(pending.display_text(), "f");

            let result = pending.handle_key(plain_char('e'), Mode::Normal);

            assert!(matches!(
                result,
                VimParseResult::Complete(VimCommand::Move(
                    VimMotion::FindCharacter {
                        count: 1,
                        direction: FindDirection::Forward,
                        landing: FindLanding::OnTarget,
                        target: 'e',
                    }
                ))
            ));
            assert_eq!(pending.display_text(), "");
        }
    }
}
