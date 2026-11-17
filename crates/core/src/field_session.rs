use crate::field_session_protocol::{
    CaretChangeOutcome, CaretChangeReply, FieldInputFacts, FieldSessionFailure,
    FieldSessionId, FieldSessionUpdate, FieldSnapshotFailure,
    FieldSnapshotReply, InputId, KeyHandlingDecision, KeyInput, KeyResponse,
    Mode, OperationId, PlatformRequest, UiState,
};
use crate::key::Key;
use crate::motion::{Utf16Offset, find_char_position};
use crate::pending_command::{
    PendingCommand, VimCommand, VimMotion, VimParseResult,
};

/// Owns Vim state for one interaction with a focused field
pub struct FieldSession {
    id: FieldSessionId,
    mode: Mode,
    pending_command: PendingCommand,
    execution: FieldExecutionState,
    next_operation_id: u64,
    lifecycle: FieldSessionLifecycle,
}

enum FieldSessionLifecycle {
    Active,
    Retired,
}

enum FieldExecutionState {
    Idle,
    AwaitingFieldSnapshot {
        operation_id: OperationId,
        command: VimCommand,
    },
    AwaitingCaretChange {
        operation_id: OperationId,
        expected_position: Utf16Offset,
        planning_text: Vec<u16>,
    },
}

impl FieldExecutionState {
    pub fn operation_id(&self) -> Option<OperationId> {
        match self {
            Self::Idle => None,
            Self::AwaitingFieldSnapshot { operation_id, .. }
            | Self::AwaitingCaretChange { operation_id, .. } => {
                Some(*operation_id)
            }
        }
    }
}

impl FieldSession {
    pub fn new(id: FieldSessionId) -> Self {
        Self {
            id,
            mode: Mode::Insert,
            pending_command: PendingCommand::new(),
            execution: FieldExecutionState::Idle,
            next_operation_id: 0,
            lifecycle: FieldSessionLifecycle::Active,
        }
    }

    pub fn ui_state(&self) -> UiState {
        UiState {
            mode: self.mode,
            pending_input: self.pending_command.display_text(),
        }
    }

    pub fn handle_input_key(
        &mut self,
        _input_id: InputId,
        input: KeyInput,
        _facts: FieldInputFacts,
    ) -> KeyResponse {
        if self.is_retired() {
            // If this session is retired, we should passthru keys to the OS
            return KeyResponse {
                decision: KeyHandlingDecision::PassThrough,
                update: FieldSessionUpdate {
                    ui_state: self.ui_state(),
                    requests: Vec::new(),
                    failure: None,
                },
            };
        }

        match self.mode {
            Mode::Insert => {
                // TODO(VIM-36): Enter Normal entry through a configured
                // gesture, subject to eligibility and composition facts. Until
                // then, pass all Insert input through.
                KeyResponse {
                    decision: KeyHandlingDecision::PassThrough,
                    update: FieldSessionUpdate {
                        ui_state: self.ui_state(),
                        requests: Vec::new(),
                        failure: None,
                    },
                }
            }
            Mode::Normal => {
                if !matches!(&self.execution, FieldExecutionState::Idle) {
                    // TODO(VIM-38): Defer and queue input while platform work
                    // is pending.
                    return KeyResponse {
                        decision: KeyHandlingDecision::Consume,
                        update: FieldSessionUpdate {
                            ui_state: self.ui_state(),
                            requests: Vec::new(),
                            failure: Some(FieldSessionFailure::SessionBusy),
                        },
                    };
                }

                if input.modifiers.has_non_shift_modifiers() {
                    // TODO(VIM-41): Apply interrupt and host-shortcut policies
                    self.pending_command = PendingCommand::new();

                    return KeyResponse {
                        decision: KeyHandlingDecision::Consume,
                        update: FieldSessionUpdate {
                            ui_state: self.ui_state(),
                            requests: Vec::new(),
                            failure: Some(
                                FieldSessionFailure::UnsupportedModifiedInput,
                            ),
                        },
                    };
                }

                self.handle_idle_normal_key(input.key)
            }
        }
    }

    pub fn handle_snapshot_reply(
        &mut self,
        reply: FieldSnapshotReply<'_>,
    ) -> FieldSessionUpdate {
        if self.is_retired()
            || !self
                .matches_snapshot_request(reply.session_id, reply.operation_id)
        {
            return FieldSessionUpdate {
                ui_state: self.ui_state(),
                requests: Vec::new(),
                failure: None,
            };
        }

        let previous_execution =
            std::mem::replace(&mut self.execution, FieldExecutionState::Idle);

        let FieldExecutionState::AwaitingFieldSnapshot { command, .. } =
            previous_execution
        else {
            unreachable!("snapshot reply already matched execution state");
        };

        match reply.result {
            Ok(snapshot) => {
                if snapshot.selection().length() != 0 {
                    // This Normal-mode find requires a collapsed caret.
                    //
                    // TODO(VIM-36): Handle existing selections during mode entry.
                    // TODO(VIM-40): Reconcile invalid context when safe instead of retiring.
                    self.retire();

                    return FieldSessionUpdate {
                        ui_state: self.ui_state(),
                        requests: Vec::new(),
                        failure: Some(
                            FieldSessionFailure::InvalidPlanningContext,
                        ),
                    };
                }

                let VimCommand::Move(VimMotion::FindCharacter {
                    count,
                    direction,
                    target,
                }) = command;

                let destination = find_char_position(
                    snapshot.text(),
                    Utf16Offset(snapshot.selection().start()),
                    target,
                    direction,
                    count as usize,
                );

                let requests =
                    match destination {
                        Ok(Some(position)) => {
                            vec![self.request_caret_change(
                                position,
                                snapshot.text(),
                            )]
                        }
                        Ok(None) => Vec::new(),
                        Err(_) => {
                            // TODO(VIM-40): Reconcile invalid context when safe
                            // instead of retiring it
                            self.retire();

                            return FieldSessionUpdate {
                                ui_state: self.ui_state(),
                                requests: Vec::new(),
                                failure: Some(
                                    FieldSessionFailure::InvalidPlanningContext,
                                ),
                            };
                        }
                    };

                FieldSessionUpdate {
                    requests,
                    ui_state: self.ui_state(),
                    failure: None,
                }
            }
            Err(FieldSnapshotFailure::AcquisitionFailed) => {
                FieldSessionUpdate {
                    ui_state: self.ui_state(),
                    requests: Vec::new(),
                    failure: Some(
                        FieldSessionFailure::SnapshotAcquisitionFailed,
                    ),
                }
            }
            Err(FieldSnapshotFailure::TargetUnavailable) => {
                self.retire();

                FieldSessionUpdate {
                    ui_state: self.ui_state(),
                    requests: Vec::new(),
                    failure: Some(FieldSessionFailure::FieldTargetUnavailable),
                }
            }
        }
    }

    pub fn handle_caret_change_reply(
        &mut self,
        reply: CaretChangeReply<'_>,
    ) -> FieldSessionUpdate {
        let mut failure = None;

        if !self.is_retired()
            && self.matches_caret_change_request(
                reply.session_id,
                reply.operation_id,
            )
            && let FieldExecutionState::AwaitingCaretChange {
                expected_position,
                planning_text,
                ..
            } = &self.execution
        {
            match reply.outcome {
                CaretChangeOutcome::Unresolved => {}
                CaretChangeOutcome::Finished { readback } => {
                    let verification = match readback {
                        Ok(snapshot)
                            if snapshot.text() == planning_text.as_slice()
                                && snapshot.selection().start()
                                    == expected_position.0
                                && snapshot.selection().length() == 0 =>
                        {
                            Ok(())
                        }
                        Ok(_) => {
                            // Usable readback, but we are not matching the
                            // if booleans above (wrong result)
                            Err(FieldSessionFailure::CaretReadbackMismatch)
                        }
                        Err(_) => {
                            Err(FieldSessionFailure::CaretReadbackUnavailable)
                        }
                    };

                    match verification {
                        Ok(()) => self.execution = FieldExecutionState::Idle,
                        Err(reason) => {
                            // TODO(VIM-40): Reconcile readback failures when safe
                            self.retire();
                            failure = Some(reason);
                        }
                    }
                }

                CaretChangeOutcome::RefusedBeforeChange => {
                    self.execution = FieldExecutionState::Idle;
                    failure = Some(FieldSessionFailure::CaretChangeRefused);
                }
            }
        }

        FieldSessionUpdate {
            ui_state: self.ui_state(),
            requests: Vec::new(),
            failure,
        }
    }

    fn is_retired(&self) -> bool {
        matches!(self.lifecycle, FieldSessionLifecycle::Retired)
    }

    fn retire(&mut self) {
        self.lifecycle = FieldSessionLifecycle::Retired;
        self.mode = Mode::Insert;
        self.pending_command = PendingCommand::new();
    }

    fn matches_snapshot_request(
        &self,
        session_id: FieldSessionId,
        operation_id: OperationId,
    ) -> bool {
        session_id == self.id
            && self.execution.operation_id() == Some(operation_id)
            && matches!(
                &self.execution,
                FieldExecutionState::AwaitingFieldSnapshot { .. }
            )
    }

    fn matches_caret_change_request(
        &self,
        session_id: FieldSessionId,
        operation_id: OperationId,
    ) -> bool {
        session_id == self.id
            && self.execution.operation_id() == Some(operation_id)
            && matches!(
                &self.execution,
                FieldExecutionState::AwaitingCaretChange { .. }
            )
    }

    fn handle_idle_normal_key(&mut self, key: Key) -> KeyResponse {
        let platform_requests = match self.pending_command.handle_key(key) {
            VimParseResult::Complete(command) => {
                vec![self.request_command_snapshot(command)]
            }
            VimParseResult::Pending
            | VimParseResult::Canceled
            | VimParseResult::Unsupported => Vec::new(),
        };

        KeyResponse {
            decision: KeyHandlingDecision::Consume,
            update: FieldSessionUpdate {
                ui_state: self.ui_state(),
                requests: platform_requests,
                failure: None,
            },
        }
    }

    fn request_command_snapshot(
        &mut self,
        command: VimCommand,
    ) -> PlatformRequest {
        let operation_id = self.allocate_operation_id();

        self.execution = FieldExecutionState::AwaitingFieldSnapshot {
            operation_id,
            command,
        };

        PlatformRequest::ReadFieldSnapshot {
            session_id: self.id,
            operation_id,
        }
    }

    fn allocate_operation_id(&mut self) -> OperationId {
        let id = OperationId(self.next_operation_id);

        self.next_operation_id = self
            .next_operation_id
            .checked_add(1)
            .expect("operation ID counter exhausted");

        id
    }

    fn request_caret_change(
        &mut self,
        position: Utf16Offset,
        planning_text: &[u16],
    ) -> PlatformRequest {
        let operation_id = self.allocate_operation_id();

        self.execution = FieldExecutionState::AwaitingCaretChange {
            operation_id,
            expected_position: position,
            planning_text: planning_text.to_vec(),
        };

        PlatformRequest::SetCaret {
            session_id: self.id,
            operation_id,
            position,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::field_session_protocol::{CompositionState, Modifiers};

    fn supported_field_facts() -> FieldInputFacts {
        FieldInputFacts {
            can_read_text_and_selection: true,
            can_set_selection: true,
            is_password: false,
            composition: CompositionState::Inactive,
        }
    }

    mod session_flow {
        use super::*;
        use crate::field_snapshot::FieldSnapshot;

        // A plain-text fake adapter. It executes requests and reports its own
        // modeled field state, rather than echoing a verification verdict.
        struct FakeField {
            text: Vec<u16>,
            caret: u64,
        }

        impl FakeField {
            fn fulfill(
                &mut self,
                session: &mut FieldSession,
                request: PlatformRequest,
            ) -> FieldSessionUpdate {
                match request {
                    PlatformRequest::ReadFieldSnapshot {
                        session_id,
                        operation_id,
                    } => session.handle_snapshot_reply(FieldSnapshotReply {
                        session_id,
                        operation_id,
                        result: Ok(FieldSnapshot::new(
                            &self.text, self.caret, 0,
                        )
                        .unwrap()),
                    }),
                    PlatformRequest::SetCaret {
                        session_id,
                        operation_id,
                        position,
                    } => {
                        self.caret = position.0;
                        session.handle_caret_change_reply(CaretChangeReply {
                            session_id,
                            operation_id,
                            outcome: CaretChangeOutcome::Finished {
                                readback: Ok(FieldSnapshot::new(
                                    &self.text, self.caret, 0,
                                )
                                .unwrap()),
                            },
                        })
                    }
                }
            }
        }

        fn normal_session() -> FieldSession {
            let mut session = FieldSession::new(FieldSessionId(1));
            // Explicit fake-harness precondition; native activation is VIM-36.
            session.mode = Mode::Normal;
            session
        }

        fn begin_find(session: &mut FieldSession, first_input: u64) {
            session.handle_input_key(
                InputId(first_input),
                KeyInput::for_char('f'),
                supported_field_facts(),
            );
            session.handle_input_key(
                InputId(first_input + 1),
                KeyInput::for_char('e'),
                supported_field_facts(),
            );
        }

        fn assert_unchanged_update(update: &FieldSessionUpdate) {
            assert!(update.requests.is_empty());
            assert_eq!(update.failure, None);
            assert_eq!(update.ui_state.mode, Mode::Normal);
            assert_eq!(update.ui_state.pending_input, "");
        }

        #[test]
        fn verifies_counted_unicode_finds_in_both_directions_with_fake_adapter()
        {
            // UTF-16 offsets: emoji 0..2, e at 3, e+accent at 5..7, e at 8.
            for (command, origin) in [('f', 0), ('F', 9)] {
                let mut session = normal_session();
                let mut field = FakeField {
                    text: "😀 e e\u{301} e".encode_utf16().collect(),
                    caret: origin,
                };
                for (id, character, display) in [
                    (1, '2', "2".to_string()),
                    (2, command, format!("2{command}")),
                ] {
                    let response = session.handle_input_key(
                        InputId(id),
                        KeyInput::for_char(character),
                        supported_field_facts(),
                    );
                    assert_eq!(response.decision, KeyHandlingDecision::Consume);
                    assert_eq!(response.update.failure, None);
                    assert!(response.update.requests.is_empty());
                    assert_eq!(response.update.ui_state.pending_input, display);
                }
                let response = session.handle_input_key(
                    InputId(3),
                    KeyInput::for_char('e'),
                    supported_field_facts(),
                );
                assert_eq!(response.update.ui_state.pending_input, "");
                assert!(matches!(
                    response.update.requests.as_slice(),
                    [PlatformRequest::ReadFieldSnapshot {
                        session_id: FieldSessionId(1),
                        operation_id: OperationId(0),
                    }]
                ));
                let request =
                    response.update.requests.into_iter().next().unwrap();
                let update = field.fulfill(&mut session, request);
                assert_eq!(update.failure, None);
                assert_eq!(field.caret, origin);
                // Independently expected position, not computed by the planner.
                assert!(matches!(
                    update.requests.as_slice(),
                    [PlatformRequest::SetCaret {
                        session_id: FieldSessionId(1),
                        operation_id: OperationId(1),
                        position: Utf16Offset(5),
                    }]
                ));
                assert!(matches!(
                    session.execution,
                    FieldExecutionState::AwaitingCaretChange { .. }
                ));
                let update = field.fulfill(
                    &mut session,
                    update.requests.into_iter().next().unwrap(),
                );
                assert_eq!(field.caret, 5);
                assert_unchanged_update(&update);
                assert!(matches!(session.execution, FieldExecutionState::Idle));
                assert!(!session.is_retired());
            }
        }

        #[test]
        fn ignores_snapshot_replies_with_wrong_session_or_operation() {
            for (session_id, operation_id) in [
                (FieldSessionId(2), OperationId(0)),
                (FieldSessionId(1), OperationId(99)),
            ] {
                let mut session = normal_session();
                begin_find(&mut session, 1);
                let update =
                    session.handle_snapshot_reply(FieldSnapshotReply {
                        session_id,
                        operation_id,
                        // If incorrectly accepted, this retires the session.
                        result: Err(FieldSnapshotFailure::TargetUnavailable),
                    });
                assert_unchanged_update(&update);
                assert!(!session.is_retired());
                assert!(matches!(
                    &session.execution,
                    FieldExecutionState::AwaitingFieldSnapshot {
                        operation_id: OperationId(0),
                        command: VimCommand::Move(VimMotion::FindCharacter {
                            count: 1,
                            target: 'e',
                            ..
                        }),
                    }
                ));
            }
        }

        #[test]
        fn ignores_caret_replies_with_wrong_session_or_operation() {
            for (session_id, operation_id) in [
                (FieldSessionId(2), OperationId(1)),
                (FieldSessionId(1), OperationId(99)),
            ] {
                let mut session = normal_session();
                begin_find(&mut session, 1);
                let text: Vec<u16> = "hello".encode_utf16().collect();
                session.handle_snapshot_reply(FieldSnapshotReply {
                    session_id: FieldSessionId(1),
                    operation_id: OperationId(0),
                    result: Ok(FieldSnapshot::new(&text, 0, 0).unwrap()),
                });
                let update =
                    session.handle_caret_change_reply(CaretChangeReply {
                        session_id,
                        operation_id,
                        outcome: CaretChangeOutcome::RefusedBeforeChange,
                    });
                assert_unchanged_update(&update);
                assert!(
                    matches!(&session.execution, FieldExecutionState::AwaitingCaretChange {
                    operation_id: OperationId(1), expected_position: Utf16Offset(1), planning_text,
                } if planning_text == &text)
                );
            }
        }

        #[test]
        fn duplicate_success_replies_cannot_repeat_or_complete_new_work() {
            let mut session = normal_session();
            begin_find(&mut session, 1);
            let text: Vec<u16> = "hello".encode_utf16().collect();
            let snapshot_reply = || FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Ok(FieldSnapshot::new(&text, 0, 0).unwrap()),
            };
            let caret_reply = || CaretChangeReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(1),
                outcome: CaretChangeOutcome::Finished {
                    readback: Ok(FieldSnapshot::new(&text, 1, 0).unwrap()),
                },
            };
            session.handle_snapshot_reply(snapshot_reply());
            assert_unchanged_update(
                &session.handle_snapshot_reply(snapshot_reply()),
            );
            assert!(matches!(
                session.execution,
                FieldExecutionState::AwaitingCaretChange {
                    operation_id: OperationId(1),
                    ..
                }
            ));
            session.handle_caret_change_reply(caret_reply());
            assert_unchanged_update(
                &session.handle_caret_change_reply(caret_reply()),
            );
            assert!(matches!(session.execution, FieldExecutionState::Idle));

            begin_find(&mut session, 3);
            assert_unchanged_update(
                &session.handle_snapshot_reply(snapshot_reply()),
            );
            assert!(matches!(
                session.execution,
                FieldExecutionState::AwaitingFieldSnapshot {
                    operation_id: OperationId(2),
                    ..
                }
            ));
            session.handle_snapshot_reply(FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(2),
                result: Ok(FieldSnapshot::new(&text, 0, 0).unwrap()),
            });
            assert_unchanged_update(
                &session.handle_caret_change_reply(caret_reply()),
            );
            assert!(matches!(
                session.execution,
                FieldExecutionState::AwaitingCaretChange {
                    operation_id: OperationId(3),
                    ..
                }
            ));
        }

        #[test]
        fn retired_session_ignores_matching_snapshot_reply() {
            let mut session = normal_session();
            begin_find(&mut session, 1);
            session.retire();
            let text: Vec<u16> = "hello".encode_utf16().collect();
            let update = session.handle_snapshot_reply(FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Ok(FieldSnapshot::new(&text, 0, 0).unwrap()),
            });
            assert!(update.requests.is_empty());
            assert_eq!(update.failure, None);
            assert_eq!(update.ui_state.mode, Mode::Insert);
            assert_eq!(update.ui_state.pending_input, "");
            assert!(session.is_retired());
            assert!(matches!(
                session.execution,
                FieldExecutionState::AwaitingFieldSnapshot {
                    operation_id: OperationId(0),
                    ..
                }
            ));
        }

        #[test]
        fn insufficient_matches_finish_normally_and_next_find_uses_fresh_snapshot()
         {
            let mut session = normal_session();
            session.handle_input_key(
                InputId(1),
                KeyInput::for_char('2'),
                supported_field_facts(),
            );

            begin_find(&mut session, 2);
            let text: Vec<u16> = "hello".encode_utf16().collect();
            let update = session.handle_snapshot_reply(FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Ok(FieldSnapshot::new(&text, 0, 0).unwrap()),
            });

            assert_unchanged_update(&update);
            assert!(matches!(session.execution, FieldExecutionState::Idle));
            assert!(!session.is_retired());

            session.handle_input_key(
                InputId(4),
                KeyInput::for_char('f'),
                supported_field_facts(),
            );

            let response = session.handle_input_key(
                InputId(5),
                KeyInput::for_char('e'),
                supported_field_facts(),
            );

            assert!(matches!(
                response.update.requests.as_slice(),
                [PlatformRequest::ReadFieldSnapshot {
                    operation_id: OperationId(1),
                    ..
                }]
            ));
            assert!(matches!(
                &session.execution,
                FieldExecutionState::AwaitingFieldSnapshot {
                    command: VimCommand::Move(VimMotion::FindCharacter {
                        count: 1,
                        ..
                    }),
                    ..
                }
            ));
        }

        #[test]
        fn canceled_and_unsupported_prefixes_do_not_request_snapshots() {
            for cancel in [Key::Escape, Key::Character('é')] {
                let mut session = normal_session();

                session.handle_input_key(
                    InputId(1),
                    KeyInput::for_char('3'),
                    supported_field_facts(),
                );
                session.handle_input_key(
                    InputId(2),
                    KeyInput::for_char('f'),
                    supported_field_facts(),
                );

                let response = session.handle_input_key(
                    InputId(3),
                    KeyInput {
                        key: cancel,
                        modifiers: Modifiers::default(),
                    },
                    supported_field_facts(),
                );

                assert_eq!(response.decision, KeyHandlingDecision::Consume);
                assert_unchanged_update(&response.update);
                assert!(matches!(session.execution, FieldExecutionState::Idle));

                begin_find(&mut session, 4);

                assert!(matches!(
                    &session.execution,
                    FieldExecutionState::AwaitingFieldSnapshot {
                        operation_id: OperationId(0),
                        command: VimCommand::Move(VimMotion::FindCharacter {
                            count: 1,
                            ..
                        }),
                    }
                ));
            }
        }
    }

    mod handle_caret_change_reply {
        use super::*;
        use crate::field_snapshot::FieldSnapshot;

        #[test]
        fn retires_when_caret_readback_is_unavailable() {
            let mut session = FieldSession::new(FieldSessionId(1));
            session.mode = Mode::Normal;
            session.handle_input_key(
                InputId(1),
                KeyInput::for_char('f'),
                supported_field_facts(),
            );
            session.handle_input_key(
                InputId(2),
                KeyInput::for_char('e'),
                supported_field_facts(),
            );

            let text: Vec<u16> = "hello".encode_utf16().collect();
            session.handle_snapshot_reply(FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Ok(FieldSnapshot::new(&text, 0, 0).unwrap()),
            });

            let update = session.handle_caret_change_reply(CaretChangeReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(1),
                outcome: CaretChangeOutcome::Finished {
                    readback: Err(FieldSnapshotFailure::AcquisitionFailed),
                },
            });

            assert_eq!(
                update.failure,
                Some(FieldSessionFailure::CaretReadbackUnavailable)
            );
            assert!(update.requests.is_empty());
            assert_eq!(update.ui_state.mode, Mode::Insert);
            assert_eq!(update.ui_state.pending_input, "");
            assert!(session.is_retired());
        }

        #[test]
        fn retires_on_caret_readback_mismatch() {
            let cases = [
                ("changed text", "hallo", 1, 0),
                ("wrong caret", "hello", 0, 0),
                ("nonempty selection", "hello", 1, 1),
            ];

            for (name, observed_text, start, length) in cases {
                let mut session = FieldSession::new(FieldSessionId(1));
                session.mode = Mode::Normal;
                session.handle_input_key(
                    InputId(1),
                    KeyInput::for_char('f'),
                    supported_field_facts(),
                );
                session.handle_input_key(
                    InputId(2),
                    KeyInput::for_char('e'),
                    supported_field_facts(),
                );

                let planning_text: Vec<u16> = "hello".encode_utf16().collect();

                session.handle_snapshot_reply(FieldSnapshotReply {
                    session_id: FieldSessionId(1),
                    operation_id: OperationId(0),
                    result: Ok(
                        FieldSnapshot::new(&planning_text, 0, 0).unwrap()
                    ),
                });

                let readback_text: Vec<u16> =
                    observed_text.encode_utf16().collect();
                let update =
                    session.handle_caret_change_reply(CaretChangeReply {
                        session_id: FieldSessionId(1),
                        operation_id: OperationId(1),
                        outcome: CaretChangeOutcome::Finished {
                            readback: Ok(FieldSnapshot::new(
                                &readback_text,
                                start,
                                length,
                            )
                            .unwrap()),
                        },
                    });

                assert_eq!(
                    update.failure,
                    Some(FieldSessionFailure::CaretReadbackMismatch),
                    "case: {name}",
                );

                assert!(update.requests.is_empty(), "case: {name}");
                assert_eq!(
                    update.ui_state.mode,
                    Mode::Insert,
                    "case:
  {name}"
                );
                assert!(session.is_retired(), "case: {name}");
            }
        }

        #[test]
        fn ignores_matching_caret_completion_after_retirement() {
            let mut session = FieldSession::new(FieldSessionId(1));
            session.mode = Mode::Normal;
            session.handle_input_key(
                InputId(1),
                KeyInput::for_char('f'),
                supported_field_facts(),
            );
            session.handle_input_key(
                InputId(2),
                KeyInput::for_char('e'),
                supported_field_facts(),
            );

            let text: Vec<u16> = "hello".encode_utf16().collect();
            session.handle_snapshot_reply(FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Ok(FieldSnapshot::new(&text, 0, 0).unwrap()),
            });
            assert!(matches!(
                &session.execution,
                FieldExecutionState::AwaitingCaretChange {
                    operation_id: OperationId(1),
                    ..
                }
            ));

            session.retire();

            // Correct IDs and readback would complete an active session's
            // operation, so only retirement should prevent acceptance here.
            let update = session.handle_caret_change_reply(CaretChangeReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(1),
                outcome: CaretChangeOutcome::Finished {
                    readback: Ok(FieldSnapshot::new(&text, 1, 0).unwrap()),
                },
            });

            assert!(update.requests.is_empty());
            assert_eq!(update.failure, None);
            assert_eq!(update.ui_state.mode, Mode::Insert);
            assert_eq!(update.ui_state.pending_input, "");
            assert!(session.is_retired());
            assert!(matches!(
                &session.execution,
                FieldExecutionState::AwaitingCaretChange {
                    operation_id: OperationId(1),
                    expected_position: Utf16Offset(1),
                    planning_text,
                } if planning_text == &text
            ));
        }

        #[test]
        fn unresolved_preserves_caret_change_until_verified_completion() {
            let mut session = FieldSession::new(FieldSessionId(1));
            session.mode = Mode::Normal;
            session.handle_input_key(
                InputId(1),
                KeyInput::for_char('f'),
                supported_field_facts(),
            );
            session.handle_input_key(
                InputId(2),
                KeyInput::for_char('e'),
                supported_field_facts(),
            );

            let text: Vec<u16> = "hello".encode_utf16().collect();
            session.handle_snapshot_reply(FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Ok(FieldSnapshot::new(&text, 0, 0).unwrap()),
            });

            let update = session.handle_caret_change_reply(CaretChangeReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(1),
                outcome: CaretChangeOutcome::Unresolved,
            });

            assert!(update.requests.is_empty());
            assert_eq!(update.ui_state.mode, Mode::Normal);
            assert_eq!(update.ui_state.pending_input, "");
            assert!(matches!(
                &session.execution,
                FieldExecutionState::AwaitingCaretChange {
                    operation_id: OperationId(1),
                    expected_position: Utf16Offset(1),
                    planning_text,
                } if planning_text == &text
            ));

            let update = session.handle_caret_change_reply(CaretChangeReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(1),
                outcome: CaretChangeOutcome::Finished {
                    readback: Ok(FieldSnapshot::new(&text, 1, 0).unwrap()),
                },
            });

            assert!(update.requests.is_empty());
            assert_eq!(update.ui_state.mode, Mode::Normal);
            assert_eq!(update.ui_state.pending_input, "");
            assert!(matches!(session.execution, FieldExecutionState::Idle));
        }

        #[test]
        fn accepts_verified_caret_change() {
            let mut session = FieldSession::new(FieldSessionId(1));
            session.mode = Mode::Normal;

            session.handle_input_key(
                InputId(1),
                KeyInput::for_char('f'),
                supported_field_facts(),
            );
            session.handle_input_key(
                InputId(2),
                KeyInput::for_char('e'),
                supported_field_facts(),
            );

            let text: Vec<u16> = "hello".encode_utf16().collect();
            session.handle_snapshot_reply(FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Ok(FieldSnapshot::new(&text, 0, 0).unwrap()),
            });

            assert!(matches!(
                &session.execution,
                FieldExecutionState::AwaitingCaretChange {
                    operation_id: OperationId(1),
                    ..
                }
            ));

            let update = session.handle_caret_change_reply(CaretChangeReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(1),
                outcome: CaretChangeOutcome::Finished {
                    readback: Ok(FieldSnapshot::new(&text, 1, 0).unwrap()),
                },
            });

            assert!(update.requests.is_empty());
            assert_eq!(update.ui_state.mode, Mode::Normal);
            assert_eq!(update.ui_state.pending_input, "");
            assert!(matches!(session.execution, FieldExecutionState::Idle));
        }

        #[test]
        fn refused_before_change_works() {
            let mut session = FieldSession::new(FieldSessionId(1));
            session.mode = Mode::Normal;

            session.handle_input_key(
                InputId(1),
                KeyInput::for_char('f'),
                supported_field_facts(),
            );
            session.handle_input_key(
                InputId(2),
                KeyInput::for_char('e'),
                supported_field_facts(),
            );

            let text: Vec<u16> = "hello".encode_utf16().collect();
            session.handle_snapshot_reply(FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Ok(FieldSnapshot::new(&text, 0, 0).unwrap()),
            });

            let update = session.handle_caret_change_reply(CaretChangeReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(1),
                outcome: CaretChangeOutcome::RefusedBeforeChange,
            });

            assert_eq!(
                update.failure,
                Some(FieldSessionFailure::CaretChangeRefused)
            );
            assert!(update.requests.is_empty());
            assert_eq!(update.ui_state.mode, Mode::Normal);
            assert_eq!(update.ui_state.pending_input, "");
            assert!(matches!(session.execution, FieldExecutionState::Idle));

            let duplicate =
                session.handle_caret_change_reply(CaretChangeReply {
                    session_id: FieldSessionId(1),
                    operation_id: OperationId(1),
                    outcome: CaretChangeOutcome::RefusedBeforeChange,
                });

            assert_eq!(duplicate.failure, None);
            assert!(duplicate.requests.is_empty());
            assert!(matches!(session.execution, FieldExecutionState::Idle));
        }
    }

    mod handle_snapshot_reply {
        use super::*;
        use crate::{
            field_session_protocol::FieldSnapshotFailure,
            field_snapshot::FieldSnapshot, motion::FindDirection,
            pending_command::VimMotion,
        };

        #[test]
        fn finishes_without_movement_when_find_has_no_match() {
            let mut session = FieldSession::new(FieldSessionId(1));
            session.mode = Mode::Normal;
            session.handle_input_key(
                InputId(1),
                KeyInput::for_char('f'),
                supported_field_facts(),
            );
            session.handle_input_key(
                InputId(2),
                KeyInput::for_char('z'),
                supported_field_facts(),
            );

            let text: Vec<u16> = "hello".encode_utf16().collect();
            let update = session.handle_snapshot_reply(FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Ok(FieldSnapshot::new(&text, 0, 0).unwrap()),
            });

            assert!(update.requests.is_empty());
            assert_eq!(update.failure, None);
            assert_eq!(update.ui_state.pending_input, "");
            assert_eq!(update.ui_state.mode, Mode::Normal);
            assert!(matches!(session.execution, FieldExecutionState::Idle));
            assert!(!session.is_retired());
        }

        #[test]
        fn retires_on_nonempty_selection_before_planning() {
            let mut session = FieldSession::new(FieldSessionId(1));
            session.mode = Mode::Normal;
            session.handle_input_key(
                InputId(1),
                KeyInput::for_char('f'),
                supported_field_facts(),
            );
            session.handle_input_key(
                InputId(2),
                KeyInput::for_char('e'),
                supported_field_facts(),
            );

            let text: Vec<u16> = "hello".encode_utf16().collect();
            let update = session.handle_snapshot_reply(FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Ok(FieldSnapshot::new(&text, 0, 2).unwrap()),
            });

            assert_eq!(
                update.failure,
                Some(FieldSessionFailure::InvalidPlanningContext)
            );
            assert!(update.requests.is_empty());
            assert_eq!(update.ui_state.mode, Mode::Insert);
            assert_eq!(update.ui_state.pending_input, "");
            assert!(session.is_retired());
        }

        #[test]
        fn retires_when_caret_splits_a_grapheme() {
            let mut session = FieldSession::new(FieldSessionId(1));
            session.mode = Mode::Normal;
            session.handle_input_key(
                InputId(1),
                KeyInput::for_char('f'),
                supported_field_facts(),
            );
            session.handle_input_key(
                InputId(2),
                KeyInput::for_char('e'),
                supported_field_facts(),
            );

            let text: Vec<u16> = "e\u{301} hello".encode_utf16().collect();
            let update = session.handle_snapshot_reply(FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Ok(FieldSnapshot::new(&text, 1, 0).unwrap()),
            });

            assert_eq!(
                update.failure,
                Some(FieldSessionFailure::InvalidPlanningContext)
            );
            assert!(update.requests.is_empty());
            assert_eq!(update.ui_state.mode, Mode::Insert);
            assert_eq!(update.ui_state.pending_input, "");
            assert!(session.is_retired());
        }

        #[test]
        fn retires_unavailable_target_and_passes_through_new_keys() {
            let mut session = FieldSession::new(FieldSessionId(1));
            session.mode = Mode::Normal;
            session.handle_input_key(
                InputId(1),
                KeyInput::for_char('f'),
                supported_field_facts(),
            );
            session.handle_input_key(
                InputId(2),
                KeyInput::for_char('e'),
                supported_field_facts(),
            );

            let update = session.handle_snapshot_reply(FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Err(FieldSnapshotFailure::TargetUnavailable),
            });

            assert_eq!(
                update.failure,
                Some(FieldSessionFailure::FieldTargetUnavailable)
            );
            assert!(update.requests.is_empty());
            assert_eq!(update.ui_state.mode, Mode::Insert);
            assert_eq!(update.ui_state.pending_input, "");
            assert!(session.is_retired());

            // Try sending a key after retiring the session, it should passthru
            let result = session.handle_input_key(
                InputId(3),
                KeyInput::for_char('f'),
                supported_field_facts(),
            );

            assert_eq!(result.decision, KeyHandlingDecision::PassThrough);
            assert!(result.update.requests.is_empty());
            assert_eq!(result.update.ui_state.pending_input, "");
        }

        #[test]
        fn reports_snapshot_acquisition_failure_and_ignores_duplicate() {
            let mut session = FieldSession::new(FieldSessionId(1));
            session.mode = Mode::Normal;
            session.handle_input_key(
                InputId(1),
                KeyInput::for_char('f'),
                supported_field_facts(),
            );
            session.handle_input_key(
                InputId(2),
                KeyInput::for_char('e'),
                supported_field_facts(),
            );

            let update = session.handle_snapshot_reply(FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Err(FieldSnapshotFailure::AcquisitionFailed),
            });

            assert_eq!(
                update.failure,
                Some(FieldSessionFailure::SnapshotAcquisitionFailed)
            );
            assert!(update.requests.is_empty());
            assert_eq!(update.ui_state.mode, Mode::Normal);
            assert_eq!(update.ui_state.pending_input, "");
            assert!(matches!(session.execution, FieldExecutionState::Idle));

            let duplicate = session.handle_snapshot_reply(FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Err(FieldSnapshotFailure::AcquisitionFailed),
            });

            assert_eq!(duplicate.failure, None);
            assert!(duplicate.requests.is_empty());
            assert!(matches!(session.execution, FieldExecutionState::Idle));
        }

        #[test]
        fn ignores_wrong_kind_replies_with_matching_ids() {
            let mut session = FieldSession::new(FieldSessionId(1));
            session.mode = Mode::Normal;
            session.handle_input_key(
                InputId(1),
                KeyInput::for_char('f'),
                supported_field_facts(),
            );
            session.handle_input_key(
                InputId(2),
                KeyInput::for_char('e'),
                supported_field_facts(),
            );

            let update = session.handle_caret_change_reply(CaretChangeReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                outcome: CaretChangeOutcome::RefusedBeforeChange,
            });
            assert!(update.requests.is_empty());
            assert!(matches!(
                &session.execution,
                FieldExecutionState::AwaitingFieldSnapshot {
                    operation_id: OperationId(0),
                    ..
                }
            ));

            let text: Vec<u16> = "hello".encode_utf16().collect();
            session.handle_snapshot_reply(FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Ok(FieldSnapshot::new(&text, 0, 0).unwrap()),
            });
            let update = session.handle_snapshot_reply(FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(1),
                result: Ok(FieldSnapshot::new(&text, 0, 0).unwrap()),
            });
            assert!(update.requests.is_empty());
            assert!(matches!(
                &session.execution,
                FieldExecutionState::AwaitingCaretChange {
                    operation_id: OperationId(1),
                    expected_position: Utf16Offset(1),
                    planning_text,
                } if planning_text == &text
            ));
        }

        #[test]
        fn requests_caret_change_for_matching_snapshot() {
            let mut session = FieldSession::new(FieldSessionId(1));
            session.mode = Mode::Normal;

            session.handle_input_key(
                InputId(1),
                KeyInput::for_char('f'),
                supported_field_facts(),
            );
            session.handle_input_key(
                InputId(2),
                KeyInput::for_char('e'),
                supported_field_facts(),
            );

            let text: Vec<u16> = "hello".encode_utf16().collect();
            let snapshot = FieldSnapshot::new(&text, 0, 0).unwrap();
            let update = session.handle_snapshot_reply(FieldSnapshotReply {
                session_id: session.id,
                operation_id: OperationId(0),
                result: Ok(snapshot),
            });

            assert_eq!(update.ui_state.mode, Mode::Normal);
            assert_eq!(update.ui_state.pending_input, "");
            assert!(matches!(
                update.requests.as_slice(),
                [PlatformRequest::SetCaret {
                    session_id: FieldSessionId(1),
                    operation_id: OperationId(1),
                    position: Utf16Offset(1),
                }]
            ));
            assert!(matches!(
                &session.execution,
                FieldExecutionState::AwaitingCaretChange {
                    operation_id: OperationId(1),
                    expected_position: Utf16Offset(1),
                    planning_text,
                } if planning_text == &text
            ));
        }

        #[test]
        fn ignores_reply_for_another_operation() {
            let mut session = FieldSession::new(FieldSessionId(1));
            session.mode = Mode::Normal;

            session.handle_input_key(
                InputId(1),
                KeyInput::for_char('f'),
                supported_field_facts(),
            );
            session.handle_input_key(
                InputId(2),
                KeyInput::for_char('e'),
                supported_field_facts(),
            );

            let text: Vec<u16> = "hello".encode_utf16().collect();
            let snapshot = FieldSnapshot::new(&text, 0, 0).unwrap();

            let update = session.handle_snapshot_reply(FieldSnapshotReply {
                session_id: session.id,
                operation_id: OperationId(99),
                result: Ok(snapshot),
            });

            assert!(update.requests.is_empty());
            assert_eq!(update.ui_state.mode, Mode::Normal);
            assert_eq!(update.ui_state.pending_input, "");

            assert!(matches!(
                &session.execution,
                FieldExecutionState::AwaitingFieldSnapshot {
                    operation_id: OperationId(0),
                    command: VimCommand::Move(VimMotion::FindCharacter {
                        count: 1,
                        direction: FindDirection::Forward,
                        target: 'e',
                    }),
                }
            ));
        }
    }

    mod handle_input_key {
        use super::*;
        use crate::field_snapshot::FieldSnapshot;
        use crate::motion::FindDirection;

        #[test]
        fn passes_through_insert_input_without_starting_work() {
            for key in [
                Key::Character('f'),
                Key::Escape,
                Key::Character('j'),
                Key::Character('k'),
            ] {
                let mut session = FieldSession::new(FieldSessionId(1));
                let response = session.handle_input_key(
                    InputId(1),
                    KeyInput {
                        key,
                        modifiers: Modifiers::default(),
                    },
                    supported_field_facts(),
                );

                assert_eq!(response.decision, KeyHandlingDecision::PassThrough);
                assert_eq!(response.update.ui_state.mode, Mode::Insert);
                assert_eq!(response.update.ui_state.pending_input, "");
                assert_eq!(response.update.failure, None);
                assert!(response.update.requests.is_empty());
                assert!(matches!(session.execution, FieldExecutionState::Idle));
            }
        }

        #[test]
        fn rejects_busy_input_without_replacing_pending_operation() {
            let mut session = FieldSession::new(FieldSessionId(1));
            session.mode = Mode::Normal;
            session.handle_input_key(
                InputId(1),
                KeyInput::for_char('f'),
                supported_field_facts(),
            );
            session.handle_input_key(
                InputId(2),
                KeyInput::for_char('e'),
                supported_field_facts(),
            );

            // Busy handling takes precedence even for a modified key.
            let response = session.handle_input_key(
                InputId(3),
                KeyInput {
                    key: Key::Character('x'),
                    modifiers: Modifiers {
                        control: true,
                        ..Modifiers::default()
                    },
                },
                supported_field_facts(),
            );
            assert_eq!(response.decision, KeyHandlingDecision::Consume);
            assert_eq!(
                response.update.failure,
                Some(FieldSessionFailure::SessionBusy)
            );
            assert!(response.update.requests.is_empty());
            assert!(matches!(
                &session.execution,
                FieldExecutionState::AwaitingFieldSnapshot {
                    operation_id: OperationId(0),
                    command: VimCommand::Move(VimMotion::FindCharacter {
                        count: 1,
                        direction: FindDirection::Forward,
                        target: 'e',
                    }),
                }
            ));

            let text: Vec<u16> = "hello".encode_utf16().collect();
            session.handle_snapshot_reply(FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Ok(FieldSnapshot::new(&text, 0, 0).unwrap()),
            });
            let response = session.handle_input_key(
                InputId(4),
                KeyInput::for_char('f'),
                supported_field_facts(),
            );
            assert_eq!(response.decision, KeyHandlingDecision::Consume);
            assert_eq!(
                response.update.failure,
                Some(FieldSessionFailure::SessionBusy)
            );
            assert!(response.update.requests.is_empty());
            assert_eq!(response.update.ui_state.pending_input, "");
            assert!(matches!(
                &session.execution,
                FieldExecutionState::AwaitingCaretChange {
                    operation_id: OperationId(1),
                    expected_position: Utf16Offset(1),
                    planning_text,
                } if planning_text == &text
            ));

            let update = session.handle_caret_change_reply(CaretChangeReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(1),
                outcome: CaretChangeOutcome::Finished {
                    readback: Ok(FieldSnapshot::new(&text, 1, 0).unwrap()),
                },
            });
            assert_eq!(update.failure, None);
            assert!(update.requests.is_empty());
            assert_eq!(update.ui_state.pending_input, "");
            assert!(matches!(session.execution, FieldExecutionState::Idle));

            // The rejected f was not buffered for later interpretation.
            let response = session.handle_input_key(
                InputId(5),
                KeyInput::for_char('e'),
                supported_field_facts(),
            );
            assert!(response.update.requests.is_empty());
            assert!(matches!(session.execution, FieldExecutionState::Idle));
        }

        #[test]
        fn rejects_non_shift_modifiers_and_clears_pending_input() {
            for modifiers in [
                Modifiers {
                    control: true,
                    ..Modifiers::default()
                },
                Modifiers {
                    alt: true,
                    ..Modifiers::default()
                },
                Modifiers {
                    meta: true,
                    ..Modifiers::default()
                },
            ] {
                let mut session = FieldSession::new(FieldSessionId(1));
                session.mode = Mode::Normal;
                session.handle_input_key(
                    InputId(1),
                    KeyInput::for_char('3'),
                    supported_field_facts(),
                );
                session.handle_input_key(
                    InputId(2),
                    KeyInput::for_char('f'),
                    supported_field_facts(),
                );

                let response = session.handle_input_key(
                    InputId(3),
                    KeyInput {
                        key: Key::Character('e'),
                        modifiers,
                    },
                    supported_field_facts(),
                );
                assert_eq!(response.decision, KeyHandlingDecision::Consume);
                assert_eq!(
                    response.update.failure,
                    Some(FieldSessionFailure::UnsupportedModifiedInput)
                );
                assert!(response.update.requests.is_empty());
                assert_eq!(response.update.ui_state.mode, Mode::Normal);
                assert_eq!(response.update.ui_state.pending_input, "");
                assert!(matches!(session.execution, FieldExecutionState::Idle));

                session.handle_input_key(
                    InputId(4),
                    KeyInput::for_char('f'),
                    supported_field_facts(),
                );
                session.handle_input_key(
                    InputId(5),
                    KeyInput::for_char('e'),
                    supported_field_facts(),
                );
                assert!(matches!(
                    &session.execution,
                    FieldExecutionState::AwaitingFieldSnapshot {
                        command: VimCommand::Move(VimMotion::FindCharacter {
                            count: 1,
                            ..
                        }),
                        ..
                    }
                ));
            }
        }

        #[test]
        fn accepts_shifted_character_as_find_command() {
            let mut session = FieldSession::new(FieldSessionId(1));
            session.mode = Mode::Normal;
            let response = session.handle_input_key(
                InputId(1),
                KeyInput {
                    key: Key::Character('F'),
                    modifiers: Modifiers {
                        shift: true,
                        ..Modifiers::default()
                    },
                },
                supported_field_facts(),
            );
            assert_eq!(response.decision, KeyHandlingDecision::Consume);
            assert_eq!(response.update.failure, None);
            assert_eq!(response.update.ui_state.pending_input, "F");
            assert!(response.update.requests.is_empty());

            let response = session.handle_input_key(
                InputId(2),
                KeyInput::for_char('e'),
                supported_field_facts(),
            );
            assert_eq!(response.update.failure, None);
            assert!(matches!(
                response.update.requests.as_slice(),
                [PlatformRequest::ReadFieldSnapshot { .. }]
            ));
            assert!(matches!(
                &session.execution,
                FieldExecutionState::AwaitingFieldSnapshot {
                    command: VimCommand::Move(VimMotion::FindCharacter {
                        count: 1,
                        direction: FindDirection::Backward,
                        target: 'e',
                    }),
                    ..
                }
            ));
        }

        #[test]
        fn requests_snapshot_only_after_find_target() {
            let mut session = FieldSession::new(FieldSessionId(1));
            session.mode = Mode::Normal;

            let response = session.handle_input_key(
                InputId(1),
                KeyInput {
                    key: Key::Character('f'),
                    modifiers: Modifiers::default(),
                },
                supported_field_facts(),
            );

            assert_eq!(response.decision, KeyHandlingDecision::Consume);
            assert_eq!(response.update.ui_state.pending_input, "f");
            assert!(response.update.requests.is_empty());

            let response = session.handle_input_key(
                InputId(2),
                KeyInput {
                    key: Key::Character('e'),
                    modifiers: Modifiers::default(),
                },
                supported_field_facts(),
            );

            assert_eq!(response.decision, KeyHandlingDecision::Consume);
            assert_eq!(response.update.ui_state.pending_input, "");

            assert!(matches!(
                response.update.requests.as_slice(),
                [PlatformRequest::ReadFieldSnapshot {
                    session_id: FieldSessionId(1),
                    operation_id: OperationId(0),
                }]
            ));
        }
    }
}
