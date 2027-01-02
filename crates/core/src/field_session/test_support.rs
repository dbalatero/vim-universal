use super::protocol::CompositionState;
use super::*;
use crate::config::ClipboardMode;
use crate::config::test_support::{independent_store, unnamed_plus_store};
use crate::field_snapshot::FieldSnapshot;
use crate::key::Modifiers;
use std::ops::Range;

struct HistoryEntry {
    text: Vec<u16>,
    selection: Range<usize>,
}

// A plain-text fake adapter. It executes requests and reports its own
// modeled field state, rather than echoing a verification verdict.
pub(super) struct FakeField {
    pub(super) facts: FieldInputFacts,
    pub(super) text: Vec<u16>,
    pub(super) registers: Registers,
    pub(super) clipboard: Option<Vec<u16>>,
    selection: Range<usize>,
    undo_history: Vec<HistoryEntry>,
    redo_history: Vec<HistoryEntry>,
    pub(super) retained: Vec<(InputId, char)>,
}

impl FakeField {
    /// A single pipe marks the caret; two pipes enclose selected text.
    pub(super) fn from_marked_text(marked: &str) -> Self {
        let parts: Vec<_> = marked.split('|').collect();
        let (before, selected, after) = match *parts.as_slice() {
            [before, after] => (before, "", after),
            [before, selected, after] => (before, selected, after),
            _ => panic!(
                "expected one caret or two selection markers in {marked:?}"
            ),
        };

        let mut text: Vec<_> = before.encode_utf16().collect();
        let start = text.len();
        text.extend(selected.encode_utf16());
        let selection = start..text.len();
        text.extend(after.encode_utf16());

        Self {
            facts: supported_field_facts(),
            text,
            registers: Registers::new(independent_store()),
            clipboard: None,
            selection,
            undo_history: Vec::new(),
            redo_history: Vec::new(),
            retained: Vec::new(),
        }
    }

    pub(super) fn refuse_delivery(
        &mut self,
        session: &mut FieldSession,
        delivery: PlatformRequest,
    ) -> FieldSessionUpdate {
        let PlatformRequest::DeliverInputs {
            session_id,
            operation_id,
            input_ids,
        } = delivery
        else {
            panic!("expected a delivery request, got {delivery:?}");
        };

        assert_eq!(session_id, session.id);

        for id in input_ids {
            self.take_retained(id);
        }

        session.handle_input_delivery_reply(InputDeliveryReply {
            session_id,
            operation_id,
            outcome: InputDeliveryOutcome::Refused,
        })
    }

    pub(super) fn marked_text(&self) -> String {
        let mut marked = self.text.clone();
        let marker = u16::from(b'|');
        if !self.selection.is_empty() {
            marked.insert(self.selection.end, marker);
        }
        marked.insert(self.selection.start, marker);
        String::from_utf16(&marked).expect("valid marked field text")
    }

    pub(super) fn snapshot(&self) -> FieldSnapshot<'_> {
        Self::snapshot_of(&self.text, &self.selection)
    }

    fn snapshot_of<'text>(
        text: &'text [u16],
        selection: &Range<usize>,
    ) -> FieldSnapshot<'text> {
        FieldSnapshot::new(text, selection.start as u64, selection.len() as u64)
            .expect("valid fake field selection")
    }

    pub(super) fn reply_to_deletion(
        &mut self,
        session: &mut FieldSession,
        session_id: FieldSessionId,
        operation_id: OperationId,
    ) -> FieldSessionUpdate {
        let reply = DeletionReply {
            session_id,
            operation_id,
            readback: Ok(Self::snapshot_of(&self.text, &self.selection)),
        };

        session.handle_deletion_reply(reply, &mut self.registers)
    }

    pub(super) fn reply_to_replacement(
        &mut self,
        session: &mut FieldSession,
        session_id: FieldSessionId,
        operation_id: OperationId,
    ) -> FieldSessionUpdate {
        let reply = ReplacementReply {
            session_id,
            operation_id,
            readback: Ok(Self::snapshot_of(&self.text, &self.selection)),
        };

        session.handle_replacement_reply(reply, &mut self.registers)
    }

    pub(super) fn type_char(
        &mut self,
        session: &mut FieldSession,
        id: u64,
        key: char,
    ) -> KeyResponse {
        let response =
            session.handle_input_key(InputId(id), char_input(key), self.facts);
        match response.decision {
            KeyHandlingDecision::Defer => {
                self.retained.push((InputId(id), key))
            }
            KeyHandlingDecision::PassThrough => self.insert_char(key),
            KeyHandlingDecision::Consume => {}
        }
        response
    }

    pub(super) fn insert_char(&mut self, key: char) {
        let mut buffer = [0; 2];
        self.replace_selection(key.encode_utf16(&mut buffer));
    }

    // Each replacement is one host undo step. Moving the caret adds none.
    fn replace_selection(&mut self, units: &[u16]) {
        self.redo_history.clear();
        self.undo_history.push(HistoryEntry {
            text: self.text.clone(),
            selection: self.selection.clone(),
        });

        self.text
            .splice(self.selection.clone(), units.iter().copied());
        let caret = self.selection.start + units.len();
        self.selection = caret..caret;
    }

    fn step_history(&mut self, direction: HistoryDirection) {
        let (from, to) = match direction {
            HistoryDirection::Undo => {
                (&mut self.undo_history, &mut self.redo_history)
            }
            HistoryDirection::Redo => {
                (&mut self.redo_history, &mut self.undo_history)
            }
        };

        if let Some(mut entry) = from.pop() {
            std::mem::swap(&mut self.text, &mut entry.text);
            std::mem::swap(&mut self.selection, &mut entry.selection);
            to.push(entry);
        }
    }

    pub(super) fn take_retained(&mut self, id: InputId) -> char {
        let index = self
            .retained
            .iter()
            .position(|(held, _)| *held == id)
            .unwrap_or_else(|| panic!("no retained input for {id:?}"));
        self.retained.remove(index).1
    }

    pub(super) fn fulfill(
        &mut self,
        session: &mut FieldSession,
        request: PlatformRequest,
    ) -> FieldSessionUpdate {
        self.execute(session, request)
            .expect("expected a request with a reply")
    }

    pub(super) fn execute(
        &mut self,
        session: &mut FieldSession,
        request: PlatformRequest,
    ) -> Option<FieldSessionUpdate> {
        let update = match request {
            PlatformRequest::ReadFieldSnapshot {
                session_id,
                operation_id,
            } => {
                let reply = FieldSnapshotReply {
                    session_id,
                    operation_id,
                    result: Ok(Self::snapshot_of(&self.text, &self.selection)),
                };

                session.handle_snapshot_reply(reply, &mut self.registers)
            }
            PlatformRequest::SetSelection {
                session_id,
                operation_id,
                start,
                length,
            } => {
                assert_eq!(session_id, session.id);
                let start = usize::try_from(start.0).unwrap();
                let length = usize::try_from(length).unwrap();
                self.selection = start..start + length;

                session.handle_selection_change_reply(SelectionChangeReply {
                    session_id,
                    operation_id,
                    outcome: SelectionChangeOutcome::Finished {
                        readback: Ok(self.snapshot()),
                    },
                })
            }
            PlatformRequest::DeleteRange {
                session_id,
                operation_id,
                start,
                length,
            } => {
                assert_eq!(session_id, session.id);
                let start = usize::try_from(start.0).unwrap();
                let length = usize::try_from(length).unwrap();
                // Mirror the host's select-then-delete behavior.
                self.selection = start..start + length;
                self.replace_selection(&[]);

                self.reply_to_deletion(session, session_id, operation_id)
            }
            PlatformRequest::ReplaceRange {
                session_id,
                operation_id,
                start,
                length,
                replacement,
            } => {
                assert_eq!(session_id, session.id);
                let start = usize::try_from(start.0).unwrap();
                let length = usize::try_from(length).unwrap();
                self.selection = start..start + length;
                self.replace_selection(&replacement);

                self.reply_to_replacement(session, session_id, operation_id)
            }
            PlatformRequest::ReadClipboard {
                session_id,
                operation_id,
            } => {
                assert_eq!(session_id, session.id);
                let reply = ClipboardReadReply {
                    session_id,
                    operation_id,
                    text: self.clipboard.clone(),
                };

                session.handle_clipboard_read_reply(reply, &self.registers)
            }
            PlatformRequest::WriteClipboard {
                session_id,
                operation_id,
                text,
            } => {
                assert_eq!(session_id, session.id);
                self.clipboard = Some(text);

                session.handle_clipboard_write_reply(ClipboardWriteReply {
                    session_id,
                    operation_id,
                    success: true,
                })
            }
            PlatformRequest::HighlightRange { session_id, .. } => {
                assert_eq!(session_id, session.id);
                return None;
            }
            PlatformRequest::DiscardInputs {
                session_id,
                input_ids,
            } => {
                assert_eq!(session_id, session.id);
                for id in input_ids {
                    self.take_retained(id);
                }
                return None;
            }
            PlatformRequest::DeliverInputs {
                session_id,
                operation_id,
                input_ids,
            } => {
                assert_eq!(session_id, session.id);

                if session.is_retired() {
                    for id in input_ids {
                        self.take_retained(id);
                    }

                    return None;
                }

                for id in input_ids {
                    let key = self.take_retained(id);
                    self.insert_char(key);
                }
                session.handle_input_delivery_reply(InputDeliveryReply {
                    session_id,
                    operation_id,
                    outcome: InputDeliveryOutcome::Delivered,
                })
            }
            PlatformRequest::HistoryStep {
                session_id,
                operation_id,
                direction,
            } => {
                assert_eq!(session_id, session.id);
                self.step_history(direction);

                session.handle_history_step_reply(HistoryStepReply {
                    session_id,
                    operation_id,
                    posted: true,
                    readback: Ok(self.snapshot()),
                })
            }
        };
        Some(update)
    }
}

pub(crate) fn session_clipboard_mode(session: &FieldSession) -> ClipboardMode {
    session.config.get().clipboard.mode
}

pub(super) fn supported_field_facts() -> FieldInputFacts {
    FieldInputFacts {
        can_read_text_and_selection: true,
        can_set_selection: true,
        is_password: false,
        composition: CompositionState::Inactive,
        is_multiline: true,
    }
}

pub(crate) fn visual_mode(anchor: u64, cursor: u64) -> Mode {
    Mode::Visual(
        VisualSelection::at(Utf16Offset(anchor))
            .with_cursor(Utf16Offset(cursor)),
    )
}

pub(super) fn char_input(character: char) -> KeyInput {
    KeyInput {
        key: Key::Character(character),
        modifiers: Modifiers::default(),
    }
}

pub(super) fn press_char(
    session: &mut FieldSession,
    id: u64,
    key: char,
) -> KeyResponse {
    session.handle_input_key(
        InputId(id),
        char_input(key),
        supported_field_facts(),
    )
}

pub(super) fn finish_word_motion(
    session: &mut FieldSession,
    field: &mut FakeField,
    snapshot: PlatformRequest,
) -> FieldSessionUpdate {
    let planned = field.fulfill(session, snapshot);
    assert_eq!(planned.requests.len(), 1, "expected one caret move");
    let caret_move = planned.requests.into_iter().next().unwrap();
    field.fulfill(session, caret_move)
}

pub(super) fn pending_delivery(
    field: &mut FakeField,
    session: &mut FieldSession,
    motion: char,
    key: char,
) -> PlatformRequest {
    let first = field.type_char(session, 1, motion);
    for (id, key) in [(2, 'i'), (3, key)] {
        assert_eq!(
            field.type_char(session, id, key).decision,
            KeyHandlingDecision::Defer
        );
    }
    let [snapshot] = first.update.requests.try_into().expect("one snapshot");
    let completed = finish_word_motion(session, field, snapshot);
    let [discard, delivery] = completed
        .requests
        .try_into()
        .expect("discard then delivery");
    assert!(field.execute(session, discard).is_none());
    assert_eq!(field.retained, [(InputId(3), key)]);
    delivery
}

/// Arrange a delivery for x with y waiting behind it in the registered session.
pub(crate) fn prepare_pending_delivery(
    session: &mut FieldSession,
) -> (u64, u64) {
    session.mode = Mode::Normal;
    let mut field = FakeField::from_marked_text("|one two");
    let delivery = pending_delivery(&mut field, session, 'w', 'x');
    let y = field.type_char(session, 4, 'y');
    assert_eq!(y.decision, KeyHandlingDecision::Defer);

    let PlatformRequest::DeliverInputs {
        session_id,
        operation_id,
        ..
    } = delivery
    else {
        panic!("expected delivery of x");
    };
    (session_id.0, operation_id.0)
}

pub(super) fn queue_motion_behind_deletion(
    session: &mut FieldSession,
    field: &mut FakeField,
) -> PlatformRequest {
    press_char(session, 1, 'd');
    let motion = press_char(session, 2, 'w');
    let snapshot = motion.update.requests.into_iter().next().unwrap();
    let pending = field.fulfill(session, snapshot);
    let [deletion @ PlatformRequest::DeleteRange { .. }]: [_; 1] =
        pending.requests.try_into().unwrap()
    else {
        panic!("expected dw to request a deletion");
    };

    let later = field.type_char(session, 3, 'w');
    assert_eq!(later.decision, KeyHandlingDecision::Defer);
    assert!(later.update.requests.is_empty());
    deletion
}

pub(crate) fn prepare_pending_clipboard_read(
    session: &mut FieldSession,
) -> FieldSessionUpdate {
    session.mode = Mode::Normal;
    session.config = unnamed_plus_store();

    press_char(session, 1, 'p').update
}

/// Leave a motion queued behind the clipboard write from a verified dw.
pub(crate) fn prepare_pending_clipboard_write(
    session: &mut FieldSession,
) -> FieldSessionUpdate {
    session.mode = Mode::Normal;
    // Keep the FFI test's clipboard policy local to this session and fake field.
    session.config = unnamed_plus_store();
    let mut field = FakeField::from_marked_text("|one two three");
    field.registers = Registers::new(session.config.clone());

    let deletion = queue_motion_behind_deletion(session, &mut field);
    field.fulfill(session, deletion)
}

pub(crate) fn prepare_pending_undo(session: &mut FieldSession) -> OperationId {
    session.mode = Mode::Normal;

    let response = press_char(session, 1, 'u');

    assert_eq!(response.decision, KeyHandlingDecision::Consume);
    assert_eq!(response.update.failure, None);
    assert_eq!(response.update.ui_state.mode, Mode::Normal);
    assert!(response.update.ui_state.pending_input.is_empty());
    let [
        PlatformRequest::HistoryStep {
            session_id,
            operation_id,
            direction: HistoryDirection::Undo,
        },
    ] = response.update.requests.as_slice()
    else {
        panic!("expected u to request only undo");
    };
    assert_eq!(*session_id, session.id);
    *operation_id
}

pub(crate) fn prepare_pending_deletion(
    session: &mut FieldSession,
) -> (u64, u64) {
    session.mode = Mode::Normal;
    let mut field = FakeField::from_marked_text("|one two three");
    let PlatformRequest::DeleteRange {
        session_id,
        operation_id,
        ..
    } = queue_motion_behind_deletion(session, &mut field)
    else {
        unreachable!()
    };
    (session_id.0, operation_id.0)
}
