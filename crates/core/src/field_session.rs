mod execution;
pub(crate) mod protocol;

use execution::{
    FieldExecutionState, FieldOperationPurpose, PendingFieldRequest,
};
use protocol::{
    DeletionReply, FieldInputFacts, FieldSessionFailure, FieldSessionId,
    FieldSessionUpdate, FieldSnapshotFailure, FieldSnapshotReply,
    HistoryDirection, HistoryStepReply, InputDeliveryOutcome,
    InputDeliveryReply, InputId, KeyHandlingDecision, KeyResponse, Mode,
    OperationId, PlatformRequest, ReplacementReply, SelectionChangeOutcome,
    SelectionChangeReply, UiState,
};
use std::collections::VecDeque;
use std::ops::Range;

use icu_segmenter::GraphemeClusterSegmenter;

use crate::config::{ClipboardMode, ConfigStore};
use crate::field_session::protocol::{
    ClipboardReadReply, ClipboardWriteReply, VisualSelection,
};
use crate::field_snapshot::FieldSnapshot;
use crate::grapheme::{GraphemeCursor, Utf16Offset, logical_line_range};
use crate::key::{Key, KeyInput, VimKey, VimModifiers};
use crate::motion::{
    CursorPolicy, DeletionPlan, MotionRange, MotionRangeKind, PreferredColumn,
    TextObjectSearch, WordEndSearch, WordForwardSearch, caret_grapheme_column,
    characterwise_range, chars_under_cursor_range, current_lines_range,
    find_char_position, inner_quote_range, inner_word_range, line_motion_range,
    normal_cursor_position, plan_line_change, plan_line_deletion,
    word_backward_position, word_end_position, word_forward_position,
};
use crate::normal_entry::plan_normal_entry_caret;
use crate::pending_command::{
    InsertPlacement, OperatorTarget, PendingCommand, PutPlacement,
    SelectionTarget, VimCommand, VimMotion, VimOperator, VimParseResult,
};
use crate::registers::{
    ClipboardWrite, PutSource, RegisterOperation, RegisterStyle,
    RegisterTarget, RegisterValue, RegisterWrite, Registers,
};
use crate::user_facing_notice::{
    UserFacingError, UserFacingNotice, UserFacingWarning,
};

struct QueuedInput {
    id: InputId,
    input: KeyInput,
    facts: FieldInputFacts,
}

/// Owns Vim state for one interaction with a focused field
pub struct FieldSession {
    id: FieldSessionId,
    config: ConfigStore,
    mode: Mode,
    pending_command: PendingCommand,
    notice: Option<UserFacingNotice>,
    execution: FieldExecutionState,
    next_operation_id: u64,
    lifecycle: FieldSessionLifecycle,
    queued_inputs: VecDeque<QueuedInput>,

    /// When we move with j/k, we want to remember what column the user started
    /// from so we can target that column if it exists on each line.
    preferred_column: Option<PreferredColumn>,

    is_multiline: bool,
}

enum FieldSessionLifecycle {
    Active,
    Retired,
}

const MAX_QUEUED_INPUTS: usize = 64;

impl FieldSession {
    pub fn new(id: FieldSessionId, config: ConfigStore) -> Self {
        Self {
            id,
            config,
            mode: Mode::Insert,
            pending_command: PendingCommand::new(),
            notice: None,
            execution: FieldExecutionState::Idle,
            next_operation_id: 0,
            lifecycle: FieldSessionLifecycle::Active,
            queued_inputs: VecDeque::new(),
            preferred_column: None,
            // This gets actually set in handle_input_key().
            is_multiline: false,
        }
    }

    pub fn ui_state(&self) -> UiState {
        UiState {
            mode: self.mode,
            pending_input: self.pending_command.display_text(),
            notice: self.notice.clone(),
        }
    }

    fn empty_update(&self) -> FieldSessionUpdate {
        FieldSessionUpdate {
            ui_state: self.ui_state(),
            requests: Vec::new(),
            failure: None,
        }
    }

    pub fn handle_input_delivery_reply(
        &mut self,
        reply: InputDeliveryReply,
    ) -> FieldSessionUpdate {
        // Return early if retired
        if self.is_retired() {
            return self.empty_update();
        }

        // Ensure we're waiting on this reply at all
        let session_matches = reply.session_id == self.id;
        let operation_matches =
            Some(reply.operation_id) == self.execution.operation_id();
        let awaiting_delivery_reply = matches!(
            self.execution.pending_request(),
            Some(PendingFieldRequest::InputDelivery { .. })
        );
        let matches =
            session_matches && operation_matches && awaiting_delivery_reply;

        if !matches {
            return self.empty_update();
        }

        match reply.outcome {
            InputDeliveryOutcome::Delivered => {
                self.execution.reset();
                self.drain_queued_inputs()
            }
            InputDeliveryOutcome::Refused | InputDeliveryOutcome::Partial => {
                self.execution.reset();

                FieldSessionUpdate {
                    requests: self
                        .discard_queued_inputs()
                        .into_iter()
                        .collect(),
                    ..self.empty_update()
                }
            }
            InputDeliveryOutcome::Unresolved => self.empty_update(),
        }
    }

    pub fn handle_input_key(
        &mut self,
        input_id: InputId,
        input: KeyInput,
        facts: FieldInputFacts,
    ) -> KeyResponse {
        self.notice = None;
        self.is_multiline = facts.is_multiline;

        if self.is_retired() {
            // If this session is retired, we should passthru keys to the OS
            return KeyResponse {
                decision: KeyHandlingDecision::PassThrough,
                update: self.empty_update(),
            };
        }

        if self.execution.is_input_suspended() {
            return self.queue_overflow_response(None);
        }

        let busy = !matches!(&self.execution, FieldExecutionState::Idle);

        if !self.queued_inputs.is_empty() || busy {
            if self.queued_inputs.len() >= MAX_QUEUED_INPUTS {
                let awaiting_field_delivery = matches!(
                    self.execution.pending_request(),
                    Some(PendingFieldRequest::InputDelivery { .. })
                );

                // Mark suspended
                let discard = if awaiting_field_delivery {
                    None
                } else {
                    if let FieldExecutionState::InFlight(operation) =
                        &mut self.execution
                    {
                        operation.suspend_input();
                    }

                    self.discard_queued_inputs()
                };

                return self.queue_overflow_response(discard);
            }

            self.queued_inputs.push_back(QueuedInput {
                id: input_id,
                input,
                facts,
            });

            return KeyResponse {
                decision: KeyHandlingDecision::Defer,
                update: self.empty_update(),
            };
        }

        match self.mode {
            Mode::Insert => {
                if Self::is_requesting_normal_entry(input, facts) {
                    let request = self.request_field_snapshot(
                        FieldOperationPurpose::EnterNormalMode,
                    );

                    return KeyResponse {
                        decision: KeyHandlingDecision::Consume,
                        update: FieldSessionUpdate {
                            ui_state: self.ui_state(),
                            requests: vec![request],
                            failure: None,
                        },
                    };
                }

                KeyResponse {
                    decision: KeyHandlingDecision::PassThrough,
                    update: self.empty_update(),
                }
            }
            Mode::Normal | Mode::Visual(_) => self.handle_command_input(input),
        }
    }

    fn warn(&mut self, warning: UserFacingWarning) {
        // Newer keys supersede this warning. An overflow notice may also
        // have been raised after the queued command was typed.
        if self.queued_inputs.is_empty() && self.notice.is_none() {
            self.notice = Some(UserFacingNotice::Warning(warning));
        }
    }

    fn queue_overflow_response(
        &mut self,
        discard: Option<PlatformRequest>,
    ) -> KeyResponse {
        self.notice = Some(UserFacingNotice::Error(
            UserFacingError::InputQueueOverflow {
                limit: MAX_QUEUED_INPUTS as u32,
            },
        ));

        KeyResponse {
            decision: KeyHandlingDecision::Consume,
            update: FieldSessionUpdate {
                ui_state: self.ui_state(),
                requests: discard.into_iter().collect(),
                failure: Some(FieldSessionFailure::QueueOverflowFailure),
            },
        }
    }

    fn is_requesting_normal_entry(
        input: KeyInput,
        facts: FieldInputFacts,
    ) -> bool {
        matches!(input.key, Key::Escape)
            && !input.modifiers.has_non_shift_modifiers()
            && facts.permits_normal_entry()
    }

    fn handle_command_input(&mut self, input: KeyInput) -> KeyResponse {
        let Ok(key) = VimKey::try_from(input) else {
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
        };

        self.handle_idle_key(key)
    }

    pub fn handle_snapshot_reply(
        &mut self,
        reply: FieldSnapshotReply<'_>,
        registers: &mut Registers,
    ) -> FieldSessionUpdate {
        if self.is_retired()
            || !self
                .matches_snapshot_request(reply.session_id, reply.operation_id)
        {
            return self.empty_update();
        }

        let Some(PendingFieldRequest::Snapshot { purpose, .. }) =
            self.execution.pending_request()
        else {
            unreachable!("snapshot reply already matched execution state")
        };

        // Copy purpose locally
        let purpose = *purpose;

        match purpose {
            FieldOperationPurpose::ExecuteCommand(command) => {
                self.handle_command_snapshot(command, reply, registers)
            }
            FieldOperationPurpose::EnterNormalMode => {
                self.handle_normal_entry_snapshot(reply)
            }
            FieldOperationPurpose::ExitVisualMode(selection) => {
                self.handle_visual_exit_snapshot(reply, selection)
            }
        }
    }

    fn handle_normal_entry_snapshot(
        &mut self,
        reply: FieldSnapshotReply<'_>,
    ) -> FieldSessionUpdate {
        match reply.result {
            Ok(snapshot) => {
                let destination = plan_normal_entry_caret(&snapshot);

                match destination {
                    Ok(position) => {
                        let request = self.request_selection_change(
                            Mode::Normal,
                            position,
                            0,
                            snapshot.text(),
                        );

                        FieldSessionUpdate {
                            ui_state: self.ui_state(),
                            requests: vec![request],
                            failure: None,
                        }
                    }
                    Err(_) => FieldSessionUpdate {
                        failure: Some(
                            FieldSessionFailure::InvalidPlanningContext,
                        ),
                        ..self.retire()
                    },
                }
            }
            Err(FieldSnapshotFailure::AcquisitionFailed) => self
                .fail_operation(FieldSessionFailure::SnapshotAcquisitionFailed),
            Err(FieldSnapshotFailure::TargetUnavailable) => {
                self.retire_unavailable_target()
            }
        }
    }

    fn handle_visual_exit_snapshot(
        &mut self,
        reply: FieldSnapshotReply<'_>,
        selection: VisualSelection,
    ) -> FieldSessionUpdate {
        match reply.result {
            Ok(snapshot) => {
                if snapshot.selection().length() == 0 {
                    self.mode = Mode::Normal;
                    return self.finish_operation();
                }

                if !selection.matches_snapshot(&snapshot) {
                    return FieldSessionUpdate {
                        failure: Some(
                            FieldSessionFailure::InvalidPlanningContext,
                        ),
                        ..self.retire()
                    };
                }

                let text = snapshot.text();
                let request = self.request_selection_change(
                    Mode::Normal,
                    normal_cursor_position(text, selection.cursor()),
                    0,
                    text,
                );

                FieldSessionUpdate {
                    requests: vec![request],
                    ..self.empty_update()
                }
            }

            Err(FieldSnapshotFailure::AcquisitionFailed) => self
                .fail_operation(FieldSessionFailure::SnapshotAcquisitionFailed),

            Err(FieldSnapshotFailure::TargetUnavailable) => {
                self.retire_unavailable_target()
            }
        }
    }

    fn retire_unavailable_target(&mut self) -> FieldSessionUpdate {
        let discard = self.discard_queued_inputs();
        self.retire();

        FieldSessionUpdate {
            ui_state: self.ui_state(),
            requests: discard.into_iter().collect(),
            failure: Some(FieldSessionFailure::FieldTargetUnavailable),
        }
    }

    fn handle_command_snapshot(
        &mut self,
        command: VimCommand,
        reply: FieldSnapshotReply<'_>,
        registers: &mut Registers,
    ) -> FieldSessionUpdate {
        match reply.result {
            Ok(snapshot) => {
                let text = snapshot.text();
                let origin = match self.mode {
                    Mode::Normal if snapshot.selection().length() == 0 => {
                        Utf16Offset(snapshot.selection().start())
                    }
                    Mode::Visual(selection)
                        if selection.matches_snapshot(&snapshot) =>
                    {
                        selection.cursor()
                    }
                    _ => {
                        // TODO(VIM-40): Reconcile invalid context when safe instead of retiring.
                        return FieldSessionUpdate {
                            failure: Some(
                                FieldSessionFailure::InvalidPlanningContext,
                            ),
                            ..self.retire()
                        };
                    }
                };

                if let VimCommand::EnterInsertMode(placement) = command {
                    return self.handle_insert(text, origin, placement);
                }

                if matches!(command, VimCommand::EnterVisualMode) {
                    return self.request_visual_selection(
                        VisualSelection::at(origin),
                        text,
                    );
                }

                if let VimCommand::Put { placement, count } = command {
                    return self
                        .handle_put(&snapshot, placement, count, registers);
                }

                if command.is_vertical_motion()
                    && self.preferred_column.is_none()
                {
                    // Track the preferred column at this point.
                    match caret_grapheme_column(text, origin) {
                        Ok(column) => {
                            self.preferred_column =
                                Some(PreferredColumn::Column(column))
                        }
                        Err(_) => {
                            return FieldSessionUpdate {
                                failure: Some(
                                    FieldSessionFailure::InvalidPlanningContext,
                                ),
                                ..self.retire()
                            };
                        }
                    }
                }

                let range = match self
                    .resolve_command_range(&command, &snapshot, origin)
                {
                    Ok(Some(range)) => range,
                    Ok(None) => return self.finish_operation(),
                    Err(failure) => {
                        return FieldSessionUpdate {
                            failure: Some(failure),
                            ..self.retire()
                        };
                    }
                };

                let request = match &command {
                    VimCommand::Move(_) => self.request_selection_change(
                        self.mode,
                        range.destination,
                        0,
                        text,
                    ),
                    VimCommand::ExtendSelection(motion) => {
                        let Mode::Visual(selection) = self.mode else {
                            unreachable!("can only extend a Visual selection")
                        };

                        let expanded = match motion {
                            VimMotion::InnerWord { .. } => {
                                selection.expand_to_range(range, text)
                            }
                            VimMotion::InnerQuote { .. } => {
                                selection.select_range(range, text)
                            }
                            _ => Some(selection.with_cursor(range.destination)),
                        };

                        let Some(selection) = expanded else {
                            return FieldSessionUpdate {
                                failure: Some(
                                    FieldSessionFailure::InvalidPlanningContext,
                                ),
                                ..self.retire()
                            };
                        };

                        return self.request_visual_selection(selection, text);
                    }
                    VimCommand::Operate { operator, target } => {
                        let range = match (operator, target) {
                            (VimOperator::Replace(_), _)
                            | (_, OperatorTarget::Selection(_)) => range,
                            (_, OperatorTarget::Motion(_)) => {
                                range.normalize_for_operator(text)
                            }
                        };

                        return match operator {
                            VimOperator::Change | VimOperator::Delete => self
                                .handle_deletion(
                                    &snapshot, range, operator, target,
                                    registers,
                                ),
                            VimOperator::Replace(ch) => self
                                .handle_replacement(
                                    &snapshot, range, *ch, target,
                                ),
                            VimOperator::Yank => {
                                self.handle_yank(&snapshot, range, registers)
                            }
                        };
                    }
                    VimCommand::HistoryStep(_)
                    | VimCommand::EnterInsertMode(_)
                    | VimCommand::EnterVisualMode
                    | VimCommand::Put { .. }
                    | VimCommand::ExitVisualMode => {
                        unreachable!(
                            "only motions and operators request a snapshot"
                        )
                    }
                };

                FieldSessionUpdate {
                    requests: vec![request],
                    ..self.empty_update()
                }
            }
            Err(FieldSnapshotFailure::AcquisitionFailed) => self
                .fail_operation(FieldSessionFailure::SnapshotAcquisitionFailed),
            Err(FieldSnapshotFailure::TargetUnavailable) => {
                self.retire_unavailable_target()
            }
        }
    }

    fn request_clipboard_read(
        &mut self,
        placement: PutPlacement,
        count: u32,
    ) -> PlatformRequest {
        let operation_id = self.allocate_operation_id();

        self.execution.set_pending_request(
            PendingFieldRequest::ClipboardRead {
                operation_id,
                placement,
                count,
            },
        );

        PlatformRequest::ReadClipboard {
            session_id: self.id,
            operation_id,
        }
    }

    fn request_history_step(
        &mut self,
        direction: HistoryDirection,
    ) -> PlatformRequest {
        let operation_id = self.allocate_operation_id();

        self.execution
            .set_pending_request(PendingFieldRequest::HistoryStep {
                operation_id,
            });

        PlatformRequest::HistoryStep {
            session_id: self.id,
            operation_id,
            direction,
        }
    }

    fn request_field_snapshot(
        &mut self,
        purpose: FieldOperationPurpose,
    ) -> PlatformRequest {
        let operation_id = self.allocate_operation_id();

        self.execution
            .set_pending_request(PendingFieldRequest::Snapshot {
                operation_id,
                purpose,
            });

        PlatformRequest::ReadFieldSnapshot {
            session_id: self.id,
            operation_id,
        }
    }

    pub fn handle_selection_change_reply(
        &mut self,
        reply: SelectionChangeReply<'_>,
    ) -> FieldSessionUpdate {
        let Some(PendingFieldRequest::SelectionChange {
            operation_id,
            expected_start,
            expected_length,
            planning_text,
            mode_after_selection,
        }) = self.execution.pending_request()
        else {
            return self.empty_update();
        };

        if self.is_retired()
            || reply.session_id != self.id
            || reply.operation_id != *operation_id
        {
            return self.empty_update();
        }

        let readback = match reply.outcome {
            SelectionChangeOutcome::Unresolved => return self.empty_update(),
            SelectionChangeOutcome::RefusedBeforeChange => {
                let failure = FieldSessionFailure::SelectionChangeRefused;
                // After overflow we need a verified readback to resume input.
                if self.execution.is_input_suspended() {
                    return FieldSessionUpdate {
                        failure: Some(failure),
                        ..self.retire()
                    };
                }
                return self.fail_operation(failure);
            }
            SelectionChangeOutcome::Finished { readback } => readback,
        };

        // TODO(VIM-40): Reconcile readback failures when safe.
        let Ok(snapshot) = readback else {
            return FieldSessionUpdate {
                failure: Some(
                    FieldSessionFailure::SelectionReadbackUnavailable,
                ),
                ..self.retire()
            };
        };

        let observed = snapshot.selection();
        if snapshot.text() != planning_text.as_slice()
            || observed.start() != expected_start.0
            || observed.length() != *expected_length
        {
            let notice = UserFacingNotice::Error(
                UserFacingError::SelectionReadbackMismatch,
            );
            return FieldSessionUpdate {
                failure: Some(FieldSessionFailure::SelectionReadbackMismatch),
                ..self.retire_with_notice(Some(notice))
            };
        }

        self.mode = *mode_after_selection;
        self.finish_operation()
    }

    pub fn handle_clipboard_read_reply(
        &mut self,
        reply: ClipboardReadReply,
        registers: &Registers,
    ) -> FieldSessionUpdate {
        let Some(PendingFieldRequest::ClipboardRead {
            operation_id,
            placement,
            count,
        }) = self.execution.pending_request()
        else {
            return self.empty_update();
        };

        if reply.session_id != self.id || reply.operation_id != *operation_id {
            return self.empty_update();
        }

        let Some(text) = reply.text else {
            return self.finish_operation();
        };

        let command = VimCommand::Put {
            placement: *placement,
            count: *count,
        };

        let value = registers.resolve_clipboard_value(text);
        self.execution.set_clipboard_value(value);

        let request = self.request_field_snapshot(
            FieldOperationPurpose::ExecuteCommand(command),
        );

        FieldSessionUpdate {
            requests: vec![request],
            ..self.empty_update()
        }
    }

    pub fn handle_clipboard_write_reply(
        &mut self,
        reply: ClipboardWriteReply,
    ) -> FieldSessionUpdate {
        let Some(PendingFieldRequest::ClipboardWrite { operation_id }) =
            self.execution.pending_request()
        else {
            return self.empty_update();
        };

        if reply.session_id != self.id || reply.operation_id != *operation_id {
            return self.empty_update();
        }

        // A failed clipboard write shouldn't discard queued typing, at least
        // for now.
        let _ = reply.success;

        self.finish_operation()
    }

    pub fn handle_history_step_reply(
        &mut self,
        reply: HistoryStepReply<'_>,
    ) -> FieldSessionUpdate {
        let Some(PendingFieldRequest::HistoryStep { operation_id }) =
            self.execution.pending_request()
        else {
            return self.empty_update();
        };

        if reply.session_id != self.id || reply.operation_id != *operation_id {
            return self.empty_update();
        }

        match reply.readback {
            Ok(snapshot) => {
                // If caret is already set, finish, otherwise collapse selection
                let selection = snapshot.selection();

                if reply.posted && selection.length() > 0 {
                    let request = self.request_selection_change(
                        self.mode,
                        Utf16Offset(selection.start()),
                        0,
                        snapshot.text(),
                    );

                    FieldSessionUpdate {
                        requests: vec![request],
                        ..self.empty_update()
                    }
                } else {
                    self.finish_operation()
                }
            }
            Err(FieldSnapshotFailure::TargetUnavailable) => {
                self.retire_unavailable_target()
            }
            Err(_) => self.finish_operation(),
        }
    }

    pub fn handle_replacement_reply(
        &mut self,
        reply: ReplacementReply<'_>,
        registers: &mut Registers,
    ) -> FieldSessionUpdate {
        let Some(PendingFieldRequest::Replacement {
            operation_id,
            expected_text,
            expected_caret,
            caret_after_replacement,
            mode_after_replacement,
            ..
        }) = self.execution.pending_request()
        else {
            return self.empty_update();
        };

        if reply.session_id != self.id || reply.operation_id != *operation_id {
            return self.empty_update();
        }

        let failure = match reply.readback {
            Ok(snapshot)
                if snapshot.text() == expected_text.as_slice()
                    && snapshot.selection().start() == expected_caret.0
                    && snapshot.selection().length() == 0 =>
            {
                let is_caret_correctly_placed =
                    caret_after_replacement == expected_caret;

                // With `o`, the host leaves the caret after the new line's
                // indentation, ready for typing. With `O`, it lands past the
                // newline, at the start of the original line. Stay in Normal
                // until the host confirms the move back to the new line.
                let next = if is_caret_correctly_placed {
                    self.mode = *mode_after_replacement;
                    None
                } else {
                    self.mode = Mode::Normal;

                    Some(self.prepare_selection_change(
                        *mode_after_replacement,
                        *caret_after_replacement,
                        0,
                        snapshot.text(),
                    ))
                };

                return self.complete_edit(next, registers);
            }
            Ok(_) => FieldSessionFailure::ReplacementReadbackMismatch,
            Err(FieldSnapshotFailure::AcquisitionFailed) => {
                FieldSessionFailure::SnapshotAcquisitionFailed
            }
            Err(FieldSnapshotFailure::TargetUnavailable) => {
                FieldSessionFailure::FieldTargetUnavailable
            }
        };

        FieldSessionUpdate {
            failure: Some(failure),
            ..self.retire()
        }
    }

    pub fn handle_deletion_reply(
        &mut self,
        reply: DeletionReply<'_>,
        registers: &mut Registers,
    ) -> FieldSessionUpdate {
        let Some(PendingFieldRequest::Deletion {
            operation_id,
            expected_text,
            expected_caret,
            mode_after_deletion,
            caret_after_deletion,
            ..
        }) = self.execution.pending_request()
        else {
            return self.empty_update();
        };

        if reply.session_id != self.id || reply.operation_id != *operation_id {
            return self.empty_update();
        }

        let failure = match reply.readback {
            Ok(snapshot)
                if snapshot.text() == expected_text.as_slice()
                    && snapshot.selection().start() == expected_caret.0
                    && snapshot.selection().length() == 0 =>
            {
                self.mode = *mode_after_deletion;

                let correction = caret_after_deletion
                    .filter(|target| target != expected_caret);

                let next = correction.map(|target| {
                    self.prepare_selection_change(
                        self.mode,
                        target,
                        0,
                        snapshot.text(),
                    )
                });

                return self.complete_edit(next, registers);
            }
            Ok(_) => FieldSessionFailure::DeletionReadbackMismatch,
            Err(FieldSnapshotFailure::AcquisitionFailed) => {
                FieldSessionFailure::SnapshotAcquisitionFailed
            }
            Err(FieldSnapshotFailure::TargetUnavailable) => {
                FieldSessionFailure::FieldTargetUnavailable
            }
        };

        FieldSessionUpdate {
            failure: Some(failure),
            ..self.retire()
        }
    }

    fn discard_queued_inputs(&mut self) -> Option<PlatformRequest> {
        let input_ids: Vec<InputId> = self
            .queued_inputs
            .drain(0..)
            .map(|queued_input| queued_input.id)
            .collect();

        if input_ids.is_empty() {
            return None;
        }

        Some(PlatformRequest::DiscardInputs {
            session_id: self.id,
            input_ids,
        })
    }

    fn complete_edit(
        &mut self,
        next: Option<(PendingFieldRequest, PlatformRequest)>,
        registers: &mut Registers,
    ) -> FieldSessionUpdate {
        if let Some(write) = self.execution.take_register_write() {
            self.write_register_and_defer_clipboard(registers, write);
        }

        if let Some((pending, request)) = next {
            self.execution.set_pending_request(pending);

            return FieldSessionUpdate {
                requests: vec![request],
                ..self.empty_update()
            };
        }

        self.finish_operation()
    }

    fn finish_operation(&mut self) -> FieldSessionUpdate {
        if let Some(clipboard_write) =
            self.execution.take_deferred_clipboard_write()
        {
            let (pending, request) =
                self.prepare_clipboard_write(clipboard_write);

            self.execution.set_pending_request(pending);

            return FieldSessionUpdate {
                requests: vec![request],
                ..self.empty_update()
            };
        }

        self.execution.reset();
        self.drain_queued_inputs()
    }

    fn write_register_and_defer_clipboard(
        &mut self,
        registers: &mut Registers,
        write: RegisterWrite,
    ) {
        if let Some(clipboard_write) = registers.write(write) {
            self.execution.defer_clipboard_write(clipboard_write);
        }
    }

    fn fail_operation(
        &mut self,
        failure: FieldSessionFailure,
    ) -> FieldSessionUpdate {
        self.execution.reset();

        FieldSessionUpdate {
            ui_state: self.ui_state(),
            requests: self.discard_queued_inputs().into_iter().collect(),
            failure: Some(failure),
        }
    }

    fn drain_queued_inputs(&mut self) -> FieldSessionUpdate {
        let mut failure = None;
        let mut requests = Vec::new();

        // Keep processing keys while idle and in normal or visual mode. This
        // allows something like '2w' in the queue to drain properly: since the
        // `2` doesn't request anything from the host adapter, we need to keep
        // processing keys until we hit the `w` which will ask for a field
        // snapshot back.
        while matches!(self.execution, FieldExecutionState::Idle) {
            // Handle any queued up inputs, if any
            let Some(queued) = self.queued_inputs.pop_front() else {
                break;
            };

            match self.mode {
                Mode::Normal | Mode::Visual(_) => {
                    let response = self.handle_command_input(queued.input);
                    requests.push(PlatformRequest::DiscardInputs {
                        session_id: self.id,
                        input_ids: vec![queued.id],
                    });

                    requests.extend(response.update.requests);
                    failure = failure.or(response.update.failure);
                }

                // We hit an ESC key in the queue for example
                Mode::Insert
                    if Self::is_requesting_normal_entry(
                        queued.input,
                        queued.facts,
                    ) =>
                {
                    requests.push(PlatformRequest::DiscardInputs {
                        session_id: self.id,
                        input_ids: vec![queued.id],
                    });
                    requests.push(self.request_field_snapshot(
                        FieldOperationPurpose::EnterNormalMode,
                    ));
                }

                Mode::Insert => {
                    let mut input_ids = vec![queued.id];
                    let drain_count = self
                        .queued_inputs
                        .iter()
                        .take_while(|queued| {
                            !Self::is_requesting_normal_entry(
                                queued.input,
                                queued.facts,
                            )
                        })
                        .count();

                    input_ids.extend(
                        self.queued_inputs
                            .drain(..drain_count)
                            .map(|next| next.id),
                    );

                    let operation_id = self.allocate_operation_id();
                    self.execution.set_pending_request(
                        PendingFieldRequest::InputDelivery { operation_id },
                    );

                    requests.push(PlatformRequest::DeliverInputs {
                        session_id: self.id,
                        operation_id,
                        input_ids,
                    });
                }
            }
        }

        FieldSessionUpdate {
            ui_state: self.ui_state(),
            requests,
            failure,
        }
    }

    fn is_retired(&self) -> bool {
        matches!(self.lifecycle, FieldSessionLifecycle::Retired)
    }

    pub fn retire(&mut self) -> FieldSessionUpdate {
        self.retire_with_notice(None)
    }

    fn retire_with_notice(
        &mut self,
        notice: Option<UserFacingNotice>,
    ) -> FieldSessionUpdate {
        self.notice = notice;
        self.lifecycle = FieldSessionLifecycle::Retired;
        self.execution.reset();
        self.mode = Mode::Insert;
        self.pending_command = PendingCommand::new();

        FieldSessionUpdate {
            ui_state: self.ui_state(),
            requests: self.discard_queued_inputs().into_iter().collect(),
            failure: None,
        }
    }

    fn matches_snapshot_request(
        &self,
        session_id: FieldSessionId,
        operation_id: OperationId,
    ) -> bool {
        session_id == self.id
            && self.execution.operation_id() == Some(operation_id)
            && matches!(
                self.execution.pending_request(),
                Some(PendingFieldRequest::Snapshot { .. })
            )
    }

    fn handle_idle_key(&mut self, key: VimKey) -> KeyResponse {
        let parsed = self.pending_command.handle_key(key, self.mode);

        if let VimParseResult::Complete(command) = &parsed {
            self.preferred_column =
                command.preferred_column(self.preferred_column);
        }

        if matches!(
            parsed,
            VimParseResult::Complete(VimCommand::EnterInsertMode(
                InsertPlacement::Here
            ))
        ) {
            self.mode = Mode::Insert;
        }

        let failure = match (&parsed, key) {
            (VimParseResult::Unsupported, VimKey(_, VimModifiers::Ctrl)) => {
                Some(FieldSessionFailure::UnsupportedModifiedInput)
            }
            _ => None,
        };

        let platform_requests = match parsed {
            // Block o/O in single line fields
            VimParseResult::Complete(VimCommand::EnterInsertMode(
                InsertPlacement::Above | InsertPlacement::Below,
            )) if !self.is_multiline => Vec::new(),
            VimParseResult::Complete(VimCommand::EnterInsertMode(
                InsertPlacement::Here,
            )) => Vec::new(),
            VimParseResult::Complete(VimCommand::Put { placement, count })
                if self.config.get().clipboard.mode
                    == ClipboardMode::UnnamedPlus =>
            {
                vec![self.request_clipboard_read(placement, count)]
            }
            VimParseResult::Complete(
                command @ (VimCommand::EnterInsertMode(_)
                | VimCommand::EnterVisualMode
                | VimCommand::ExtendSelection(_)
                | VimCommand::Move(_)
                | VimCommand::Operate { .. }
                | VimCommand::Put { .. }),
            ) => {
                vec![self.request_field_snapshot(
                    FieldOperationPurpose::ExecuteCommand(command),
                )]
            }
            VimParseResult::Complete(VimCommand::ExitVisualMode) => {
                let Mode::Visual(selection) = self.mode else {
                    unreachable!("can only exit Visual mode from Visual mode")
                };

                vec![self.request_field_snapshot(
                    FieldOperationPurpose::ExitVisualMode(selection),
                )]
            }
            VimParseResult::Complete(VimCommand::HistoryStep(direction)) => {
                vec![self.request_history_step(direction)]
            }
            VimParseResult::Unimplemented(command) => {
                self.warn(UserFacingWarning::UnsupportedCommand { command });
                Vec::new()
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
                failure,
            },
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

    fn handle_yank(
        &mut self,
        snapshot: &FieldSnapshot<'_>,
        range: MotionRange,
        registers: &mut Registers,
    ) -> FieldSessionUpdate {
        let text = snapshot.text();
        let caret = range.start();
        let style = RegisterStyle::from(&range.kind);
        let saved = range.register_range(text);

        self.write_register_and_defer_clipboard(
            registers,
            RegisterWrite {
                target: RegisterTarget::Default,
                operation: RegisterOperation::Yank,
                value: RegisterValue {
                    text: text[saved.clone()].to_vec(),
                    style,
                },
            },
        );

        let mut update = if self.mode == Mode::Normal
            && caret.0 == snapshot.selection().start()
        {
            self.finish_operation()
        } else {
            let request =
                self.request_selection_change(Mode::Normal, caret, 0, text);

            FieldSessionUpdate {
                requests: vec![request],
                ..self.empty_update()
            }
        };

        // The range belongs to this snapshot, before any queued edits.
        if !saved.is_empty() {
            let highlight = PlatformRequest::HighlightRange {
                session_id: self.id,
                start: Utf16Offset(saved.start as u64),
                length: saved.len() as u64,
            };
            update.requests.insert(0, highlight);
        }

        update
    }

    fn handle_insert(
        &mut self,
        text: &[u16],
        origin: Utf16Offset,
        placement: InsertPlacement,
    ) -> FieldSessionUpdate {
        let Ok(cursor) = GraphemeCursor::at(text, origin) else {
            return FieldSessionUpdate {
                failure: Some(FieldSessionFailure::InvalidPlanningContext),
                ..self.retire()
            };
        };

        let mut cursor = cursor.current_line_only();

        match placement {
            // noop
            InsertPlacement::Here => {}
            InsertPlacement::After => {
                cursor.advance();
            }
            InsertPlacement::LineEnd => {
                cursor.move_to_line_end();
            }
            InsertPlacement::FirstNonblank => {
                cursor.move_to_line_start();

                while cursor.is_on_blank() {
                    cursor.advance();
                }
            }
            InsertPlacement::Above | InsertPlacement::Below => {
                return self.handle_open_line(text, cursor, placement);
            }
        };

        if cursor.position() == origin {
            // Don't request a cursor change if we're already there!
            self.mode = Mode::Insert;
            return self.finish_operation();
        }

        let request = self.request_selection_change(
            Mode::Insert,
            cursor.position(),
            0,
            text,
        );

        FieldSessionUpdate {
            requests: vec![request],
            ..self.empty_update()
        }
    }

    fn handle_open_line(
        &mut self,
        text: &[u16],
        mut cursor: GraphemeCursor<'_>,
        placement: InsertPlacement,
    ) -> FieldSessionUpdate {
        cursor.move_to_line_start();
        let line_start = cursor.position().as_usize();

        while cursor.is_on_blank() {
            cursor.advance();
        }

        let first_char_position = cursor.position().as_usize();
        let indentation = &text[line_start..first_char_position];

        let newline: &[u16] = &[u16::from(b'\n')];

        let (offset, replacement_text, caret) = match placement {
            InsertPlacement::Above => (
                line_start,
                [indentation, newline].concat(),
                first_char_position,
            ),
            InsertPlacement::Below => {
                cursor.move_to_line_end();

                let line_end = cursor.position().as_usize();
                let insert_text = [newline, indentation].concat();
                let caret = line_end + insert_text.len();

                (line_end, insert_text, caret)
            }
            _ => unreachable!(),
        };

        self.request_replacement(
            text,
            offset..offset,
            replacement_text,
            caret,
            None,
            Mode::Insert,
        )
    }

    fn handle_put(
        &mut self,
        snapshot: &FieldSnapshot<'_>,
        placement: PutPlacement,
        count: u32,
        registers: &Registers,
    ) -> FieldSessionUpdate {
        let value = match self.execution.take_clipboard_value() {
            Some(value) => value,
            None => {
                let Some(PutSource::Local(value)) =
                    registers.put_source(RegisterTarget::Default)
                else {
                    return self.finish_operation();
                };

                value
            }
        };

        // A newline can submit a single-line field. Flatten embedded breaks
        // and put characterwise so we don't add a separator. Only this copy
        // changes, preserving the original register for multiline fields.
        let value = if self.is_multiline {
            value
        } else {
            value.into_single_line()
        };

        match value.style {
            RegisterStyle::Characterwise => self.handle_characterwise_put(
                snapshot,
                placement,
                count,
                &value.text,
            ),
            RegisterStyle::Linewise => self.handle_linewise_put(
                snapshot,
                placement,
                count,
                &value.text,
            ),
        }
    }

    fn handle_linewise_put(
        &mut self,
        snapshot: &FieldSnapshot<'_>,
        placement: PutPlacement,
        count: u32,
        register_text: &[u16],
    ) -> FieldSessionUpdate {
        let newline: &[u16] = &[u16::from(b'\n')];

        let text = snapshot.text();
        let selection = snapshot.selection();
        let start = Utf16Offset(selection.start());
        let line = logical_line_range(text, start.as_usize());

        let (insertion_offset, first_line_start, single_copy) = match placement
        {
            PutPlacement::Before => {
                (line.start, line.start, [register_text, newline].concat())
            }
            PutPlacement::After => (
                line.end,
                line.end + newline.len(),
                [newline, register_text].concat(),
            ),
            PutPlacement::Selection { .. } => (
                start.as_usize(),
                start.as_usize() + newline.len(),
                [newline, register_text].concat(),
            ),
        };

        let Some(mut replacement_text) = repeat_put_text(&single_copy, count)
        else {
            return self.finish_operation();
        };

        if matches!(placement, PutPlacement::Selection { .. }) {
            // Need to add a newline here
            replacement_text.extend_from_slice(newline);
        }

        let mut cursor = GraphemeCursor::at(register_text, Utf16Offset(0))
            .expect("register contains valid UTF-16")
            .current_line_only();

        while cursor.is_on_blank() {
            cursor.advance();
        }

        // Whitespace-only lines land on the last char
        if cursor.is_at_end_of_line() {
            cursor.retreat();
        }

        let caret_after_replacement =
            first_line_start + cursor.position().as_usize();

        self.request_put(
            snapshot,
            placement,
            insertion_offset,
            replacement_text,
            caret_after_replacement,
        )
    }

    fn handle_characterwise_put(
        &mut self,
        snapshot: &FieldSnapshot<'_>,
        placement: PutPlacement,
        count: u32,
        register_text: &[u16],
    ) -> FieldSessionUpdate {
        let text = snapshot.text();

        if register_text.is_empty() {
            return self.finish_operation();
        }

        let selection = snapshot.selection();
        let start = Utf16Offset(selection.start());

        let Ok(cursor) = GraphemeCursor::at(text, start) else {
            return FieldSessionUpdate {
                failure: Some(FieldSessionFailure::InvalidPlanningContext),
                ..self.retire()
            };
        };

        let mut cursor = cursor.current_line_only();

        if placement == PutPlacement::After {
            cursor.advance();
        }

        let insertion_offset = cursor.position().as_usize();

        let Some(replacement_text) = repeat_put_text(register_text, count)
        else {
            return self.finish_operation();
        };

        // Vim has differing behavior for where the cursor ends up, based on
        // new lines.
        let first_line = logical_line_range(&replacement_text, 0);
        let caret_after_replacement = if first_line.is_empty() {
            // Starts with \n, so we stay on the preceding character
            cursor.prev_boundary().unwrap_or(insertion_offset)
        } else if first_line.end < replacement_text.len() {
            // Multiline, so we need to land on first inserted char
            insertion_offset
        } else {
            // Single line puts will land on the last inserted character
            let replacement_cursor = GraphemeCursor::at(
                &replacement_text,
                Utf16Offset(replacement_text.len() as u64),
            )
            .expect("register contains valid UTF-16");

            let last_grapheme_offset = replacement_cursor
                .prev_boundary()
                .expect("replacement text is non-empty");

            insertion_offset + last_grapheme_offset
        };

        self.request_put(
            snapshot,
            placement,
            insertion_offset,
            replacement_text,
            caret_after_replacement,
        )
    }

    fn request_put(
        &mut self,
        snapshot: &FieldSnapshot<'_>,
        placement: PutPlacement,
        insertion_offset: usize,
        replacement_text: Vec<u16>,
        caret_after_replacement: usize,
    ) -> FieldSessionUpdate {
        let text = snapshot.text();
        let selection = snapshot.selection();
        let range =
            insertion_offset..insertion_offset + selection.length() as usize;

        let register_write = match placement {
            // The displaced text takes its style from the Visual selection,
            // even when the incoming register contains whole lines.
            PutPlacement::Selection {
                preserve_register: false,
            } if !range.is_empty() => Some(RegisterWrite {
                target: RegisterTarget::Default,
                operation: RegisterOperation::Delete,
                value: RegisterValue {
                    text: text[range.clone()].to_vec(),
                    style: RegisterStyle::Characterwise,
                },
            }),
            _ => None,
        };

        self.request_replacement(
            text,
            range,
            replacement_text,
            caret_after_replacement,
            register_write,
            Mode::Normal,
        )
    }

    fn handle_replacement(
        &mut self,
        snapshot: &FieldSnapshot<'_>,
        range: MotionRange,
        replacement: char,
        target: &OperatorTarget,
    ) -> FieldSessionUpdate {
        let text = snapshot.text();
        let start = range.start().as_usize();
        let end = range.end().as_usize();

        let selected = &text[start..end];
        let mut replacement_text = Vec::new();

        let mut buffer = [0; 2];
        let encoded = replacement.encode_utf16(&mut buffer);

        let mut cursor = GraphemeCursor::at(selected, Utf16Offset(0))
            .expect("replacement range contains valid UTF-16");

        let mut replaced = 0;

        while let Some(grapheme) = cursor.current() {
            if cursor.is_at_end_of_line() {
                // If we're on the \r\n ending (or \r, or \n), we want to
                // preserve the line break even when we go over a line.
                //
                // If we're replacing "abc\r\ndef" with "x", we want to end up
                // with "xxx\r\nxxx" - so we just append the grapheme to the
                // replacement here!
                replacement_text.extend_from_slice(grapheme.text());
            } else {
                replacement_text.extend_from_slice(encoded);
                replaced += 1;
            }

            cursor.advance();
        }

        if let OperatorTarget::Motion(VimMotion::CharsUnderCursor { count }) =
            target
            && replaced < *count
        {
            return self.finish_operation();
        }

        let expected_caret = start + replacement_text.len();
        let caret_after_replacement = match target {
            OperatorTarget::Motion(_) => expected_caret - encoded.len(),
            OperatorTarget::Selection(_) => start,
        };

        self.request_replacement(
            text,
            start..end,
            replacement_text,
            caret_after_replacement,
            None,
            Mode::Normal,
        )
    }

    fn request_replacement(
        &mut self,
        text: &[u16],
        range: Range<usize>,
        replacement_text: Vec<u16>,
        caret_after_replacement: usize,
        register_write: Option<RegisterWrite>,
        mode_after_replacement: Mode,
    ) -> FieldSessionUpdate {
        let expected_caret = range.start + replacement_text.len();
        let expected_text = [
            &text[..range.start],
            replacement_text.as_slice(),
            &text[range.end..],
        ]
        .concat();

        let operation_id = self.allocate_operation_id();

        self.execution
            .set_pending_request(PendingFieldRequest::Replacement {
                operation_id,
                expected_text,
                expected_caret: Utf16Offset(expected_caret as u64),
                caret_after_replacement: Utf16Offset(
                    caret_after_replacement as u64,
                ),
                register_write,
                mode_after_replacement,
            });

        let request = PlatformRequest::ReplaceRange {
            session_id: self.id,
            operation_id,
            start: Utf16Offset(range.start as u64),
            length: range.len() as u64,
            replacement: replacement_text,
        };

        FieldSessionUpdate {
            requests: vec![request],
            ..self.empty_update()
        }
    }

    fn handle_deletion(
        &mut self,
        snapshot: &FieldSnapshot<'_>,
        range: MotionRange,
        operator: &VimOperator,
        target: &OperatorTarget,
        registers: &mut Registers,
    ) -> FieldSessionUpdate {
        let text = snapshot.text();
        let (mode, operation) = match operator {
            VimOperator::Change => (Mode::Insert, RegisterOperation::Change),
            VimOperator::Delete => (Mode::Normal, RegisterOperation::Delete),
            VimOperator::Replace(_) | VimOperator::Yank => {
                unreachable!("only change and delete use deletion handling")
            }
        };

        let preferred_column = self.preferred_column.take();

        let style = RegisterStyle::from(&range.kind);
        let plan = Self::plan_operator_deletion(
            text,
            range,
            operator,
            preferred_column,
        );

        let register_write = RegisterWrite {
            target: RegisterTarget::Default,
            operation,
            value: RegisterValue {
                text: text[plan.register_range.clone()].to_vec(),
                style,
            },
        };

        let request = if plan.delete_range.is_empty() {
            let change_writes_to_register = *operator == VimOperator::Change
                && target.writes_register_on_empty_change();

            if style == RegisterStyle::Linewise || change_writes_to_register {
                self.write_register_and_defer_clipboard(
                    registers,
                    register_write,
                );
            }

            if let Some(position) = plan.caret_after_deletion
                && (
                    // `cc` may need to move past the indent.
                    position.0 != snapshot.selection().start()
                    // `vC` may still have the newline selected.
                    || snapshot.selection().length() != 0
                )
            {
                self.request_selection_change(mode, position, 0, text)
            } else {
                self.mode = mode;
                return self.finish_operation();
            }
        } else {
            self.request_delete_range(text, plan, mode, register_write)
        };

        FieldSessionUpdate {
            requests: vec![request],
            ..self.empty_update()
        }
    }

    fn plan_operator_deletion(
        text: &[u16],
        range: MotionRange,
        operator: &VimOperator,
        preferred_column: Option<PreferredColumn>,
    ) -> DeletionPlan {
        match range.kind {
            MotionRangeKind::Characterwise(endpoint) => {
                let deletion = characterwise_range(
                    text,
                    range.origin,
                    range.destination,
                    endpoint,
                );

                let ends_at_line_end = match text.get(deletion.end) {
                    None => true,
                    Some(&unit) => {
                        unit == u16::from(b'\n') || unit == u16::from(b'\r')
                    }
                };

                let caret_after_deletion = if deletion.is_empty() {
                    Some(range.origin)
                } else if matches!(operator, VimOperator::Delete)
                    && ends_at_line_end
                {
                    let line_start =
                        logical_line_range(text, deletion.start).start;
                    let surviving_prefix = &text[line_start..deletion.start];

                    GraphemeClusterSegmenter::new()
                        .segment_utf16(surviving_prefix)
                        .take_while(|&offset| offset < surviving_prefix.len())
                        .last()
                        .map(|offset| Utf16Offset((line_start + offset) as u64))
                } else {
                    None
                };

                DeletionPlan {
                    delete_range: deletion.clone(),
                    register_range: deletion,
                    caret_after_deletion,
                }
            }
            MotionRangeKind::Linewise => match operator {
                VimOperator::Change => plan_line_change(text, &range),
                VimOperator::Delete => {
                    plan_line_deletion(text, &range, preferred_column)
                }
                VimOperator::Replace(_) | VimOperator::Yank => {
                    unreachable!("only change and delete use deletion planning")
                }
            },
        }
    }

    fn request_delete_range(
        &mut self,
        text: &[u16],
        plan: DeletionPlan,
        mode_after_deletion: Mode,
        register_write: RegisterWrite,
    ) -> PlatformRequest {
        let range = plan.delete_range;
        let operation_id = self.allocate_operation_id();
        let expected_text = [&text[..range.start], &text[range.end..]].concat();

        self.execution
            .set_pending_request(PendingFieldRequest::Deletion {
                operation_id,
                expected_text,
                register_write: Some(register_write),
                expected_caret: Utf16Offset(range.start as u64),
                mode_after_deletion,
                caret_after_deletion: plan.caret_after_deletion,
            });

        PlatformRequest::DeleteRange {
            session_id: self.id,
            operation_id,
            start: Utf16Offset(range.start as u64),
            length: range.len() as u64,
        }
    }

    fn request_selection_change(
        &mut self,
        mode_after_selection: Mode,
        start: Utf16Offset,
        length: u64,
        planning_text: &[u16],
    ) -> PlatformRequest {
        let (pending, request) = self.prepare_selection_change(
            mode_after_selection,
            start,
            length,
            planning_text,
        );

        self.execution.set_pending_request(pending);
        request
    }

    fn prepare_clipboard_write(
        &mut self,
        write: ClipboardWrite,
    ) -> (PendingFieldRequest, PlatformRequest) {
        let operation_id = self.allocate_operation_id();

        let pending = PendingFieldRequest::ClipboardWrite { operation_id };
        let request = PlatformRequest::WriteClipboard {
            session_id: self.id,
            operation_id,
            text: write.text,
        };

        (pending, request)
    }

    fn prepare_selection_change(
        &mut self,
        mode_after_selection: Mode,
        start: Utf16Offset,
        length: u64,
        planning_text: &[u16],
    ) -> (PendingFieldRequest, PlatformRequest) {
        let operation_id = self.allocate_operation_id();

        let pending = PendingFieldRequest::SelectionChange {
            operation_id,
            mode_after_selection,
            expected_start: start,
            expected_length: length,
            planning_text: planning_text.to_vec(),
        };

        let request = PlatformRequest::SetSelection {
            session_id: self.id,
            operation_id,
            start,
            length,
        };

        (pending, request)
    }

    fn request_visual_selection(
        &mut self,
        selection: VisualSelection,
        text: &[u16],
    ) -> FieldSessionUpdate {
        let Some(range) = selection.native_range(text) else {
            return FieldSessionUpdate {
                failure: Some(FieldSessionFailure::InvalidPlanningContext),
                ..self.retire()
            };
        };

        let request = self.request_selection_change(
            Mode::Visual(selection),
            Utf16Offset(range.start as u64),
            range.len() as u64,
            text,
        );

        FieldSessionUpdate {
            requests: vec![request],
            ..self.empty_update()
        }
    }

    fn resolve_command_range(
        &self,
        command: &VimCommand,
        snapshot: &FieldSnapshot<'_>,
        origin: Utf16Offset,
    ) -> Result<Option<MotionRange>, FieldSessionFailure> {
        let text = snapshot.text();

        let cursor_policy = match command {
            VimCommand::ExtendSelection(_) => CursorPolicy::AllowPastEnd,
            _ => CursorPolicy::OnCharacter,
        };

        let motion = match command {
            VimCommand::Operate {
                target:
                    OperatorTarget::Selection(SelectionTarget::Characterwise),
                ..
            } => {
                let selection = snapshot.selection();
                let start = selection.start();
                let end = start + selection.length();

                return Ok(Some(MotionRange {
                    origin: Utf16Offset(start),
                    destination: Utf16Offset(end),
                    kind: MotionRangeKind::char_exclusive(),
                }));
            }
            VimCommand::Operate {
                target: OperatorTarget::Selection(SelectionTarget::Linewise),
                ..
            } => {
                let Mode::Visual(selection) = self.mode else {
                    unreachable!("selection targets require visual mode")
                };

                return Ok(Some(MotionRange {
                    origin,
                    destination: selection.anchor(),
                    kind: MotionRangeKind::Linewise,
                }));
            }
            VimCommand::Operate {
                operator: VimOperator::Change,
                target: OperatorTarget::Motion(VimMotion::WordForward { count }),
            } if is_nonblank_at(text, origin) => {
                // On a nonblank, `cw` counts word ends, including one under the cursor.
                return word_end_position(
                    text,
                    origin,
                    WordEndSearch::AtOrAfterOrigin,
                    *count as usize,
                    cursor_policy,
                )
                .map(Some)
                .map_err(|_| FieldSessionFailure::InvalidPlanningContext);
            }
            VimCommand::Move(motion)
            | VimCommand::ExtendSelection(motion)
            | VimCommand::Operate {
                target: OperatorTarget::Motion(motion),
                ..
            } => motion,
            VimCommand::HistoryStep(_)
            | VimCommand::EnterInsertMode(_)
            | VimCommand::EnterVisualMode
            | VimCommand::Put { .. }
            | VimCommand::ExitVisualMode => {
                unreachable!("only motions and operators have a command range")
            }
        };

        match motion {
            VimMotion::CurrentLines { count } => {
                current_lines_range(snapshot, *count)
                    .map_err(|_| FieldSessionFailure::InvalidPlanningContext)
            }
            VimMotion::WordBackward { count } => {
                word_backward_position(text, origin, *count as usize)
                    .map(Some)
                    .map_err(|_| FieldSessionFailure::InvalidPlanningContext)
            }
            VimMotion::WordEnd { count } => word_end_position(
                text,
                origin,
                WordEndSearch::AfterOrigin,
                *count as usize,
                cursor_policy,
            )
            .map(Some)
            .map_err(|_| FieldSessionFailure::InvalidPlanningContext),
            VimMotion::FindCharacter {
                count,
                direction,
                landing,
                target,
            } => find_char_position(
                text,
                origin,
                *target,
                *direction,
                *landing,
                *count as usize,
            )
            .map_err(|_| FieldSessionFailure::InvalidPlanningContext),
            VimMotion::WordForward { count } => {
                let search = match command {
                    VimCommand::Operate { .. } => WordForwardSearch::Operator,
                    _ => WordForwardSearch::Motion(cursor_policy),
                };

                word_forward_position(text, origin, *count as usize, search)
                    .map(Some)
                    .map_err(|_| FieldSessionFailure::InvalidPlanningContext)
            }
            VimMotion::Line { count, motion } => line_motion_range(
                text,
                origin,
                *motion,
                *count as usize,
                self.preferred_column,
                cursor_policy,
            )
            .map_err(|_| FieldSessionFailure::InvalidPlanningContext),
            VimMotion::InnerQuote { count, object } => inner_quote_range(
                text,
                self.text_object_search(origin),
                *object,
                *count as usize,
            )
            .map_err(|_| FieldSessionFailure::InvalidPlanningContext),
            VimMotion::InnerWord { count } => inner_word_range(
                text,
                self.text_object_search(origin),
                *count as usize,
            )
            .map_err(|_| FieldSessionFailure::InvalidPlanningContext),
            VimMotion::CharsUnderCursor { count } => {
                chars_under_cursor_range(text, origin, *count as usize)
                    .map(Some)
                    .map_err(|_| FieldSessionFailure::InvalidPlanningContext)
            }
        }
    }

    fn text_object_search(&self, origin: Utf16Offset) -> TextObjectSearch {
        match self.mode {
            Mode::Visual(selection) if !selection.is_single_grapheme() => {
                TextObjectSearch::Extend(selection)
            }
            _ => TextObjectSearch::At(origin),
        }
    }
}

fn repeat_put_text(single_copy: &[u16], count: u32) -> Option<Vec<u16>> {
    // Limit repeated puts so a large count can't allocate gigabytes of text.
    const MAX_PUT_UNITS: usize = 1_000_000;
    let count = count as usize;

    if count > 1 && single_copy.len() > MAX_PUT_UNITS / count {
        return None;
    }

    Some(single_copy.repeat(count))
}

fn is_nonblank_at(text: &[u16], position: Utf16Offset) -> bool {
    let Ok(index) = usize::try_from(position.0) else {
        return false;
    };

    match text.get(index).copied() {
        None | Some(0x0000 | 0x0009 | 0x000A | 0x000D | 0x0020) => false,
        Some(_) => true,
    }
}

#[cfg(test)]
pub(crate) mod test_support;

#[cfg(test)]
mod tests {
    use super::test_support::{char_input, supported_field_facts};
    use super::*;
    use crate::config::test_support::{independent_store, unnamed_plus_store};
    use crate::field_session::protocol::CompositionState;
    use crate::key::Modifiers;
    use crate::motion::FindLanding;

    fn independent_session(id: u64) -> FieldSession {
        FieldSession::new(FieldSessionId(id), independent_store())
    }

    fn independent_session_with_registers() -> (FieldSession, Registers) {
        let session = independent_session(1);
        let registers = Registers::new(session.config.clone());
        (session, registers)
    }

    mod normal_entry_flow {
        use super::*;
        use crate::field_snapshot::FieldSnapshot;

        fn send_escape(session: &mut FieldSession) -> KeyResponse {
            session.handle_input_key(
                InputId(1),
                KeyInput {
                    key: Key::Escape,
                    modifiers: Modifiers::default(),
                },
                supported_field_facts(),
            )
        }

        fn awaiting_entry_snapshot() -> FieldSession {
            let mut session = independent_session(1);
            let response = send_escape(&mut session);
            assert_eq!(response.decision, KeyHandlingDecision::Consume);
            assert!(matches!(
                response.update.requests.as_slice(),
                [PlatformRequest::ReadFieldSnapshot {
                    session_id: FieldSessionId(1),
                    operation_id: OperationId(0),
                }]
            ));
            session
        }

        fn awaiting_entry_caret(text: &[u16]) -> FieldSession {
            let mut session = awaiting_entry_snapshot();
            let mut registers = Registers::new(session.config.clone());
            let reply = FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Ok(FieldSnapshot::new(text, 2, 0).unwrap()),
            };
            let update = session.handle_snapshot_reply(reply, &mut registers);
            assert!(matches!(
                update.requests.as_slice(),
                [PlatformRequest::SetSelection {
                    session_id: FieldSessionId(1),
                    operation_id: OperationId(1),
                    start: Utf16Offset(1),
                    length: 0,
                }]
            ));
            session
        }

        fn assert_insert_update(
            update: &FieldSessionUpdate,
            failure: Option<FieldSessionFailure>,
        ) {
            assert_eq!(update.ui_state.mode, Mode::Insert);
            assert!(update.ui_state.pending_input.is_empty());
            assert!(update.requests.is_empty());
            assert_eq!(update.failure, failure);
        }

        #[test]
        fn escape_respects_field_capabilities_and_composition() {
            let cases = [
                ("inactive", supported_field_facts(), true),
                (
                    "unknown",
                    FieldInputFacts {
                        composition: CompositionState::Unknown,
                        ..supported_field_facts()
                    },
                    true,
                ),
                (
                    "active",
                    FieldInputFacts {
                        composition: CompositionState::Active,
                        ..supported_field_facts()
                    },
                    false,
                ),
                (
                    "cannot read",
                    FieldInputFacts {
                        can_read_text_and_selection: false,
                        ..supported_field_facts()
                    },
                    false,
                ),
                (
                    "cannot set selection",
                    FieldInputFacts {
                        can_set_selection: false,
                        ..supported_field_facts()
                    },
                    false,
                ),
                (
                    "password",
                    FieldInputFacts {
                        is_password: true,
                        ..supported_field_facts()
                    },
                    false,
                ),
            ];

            for (name, facts, eligible) in cases {
                let mut session = independent_session(1);

                let response = session.handle_input_key(
                    InputId(1),
                    KeyInput {
                        key: Key::Escape,
                        modifiers: Modifiers::default(),
                    },
                    facts,
                );

                assert_eq!(
                    response.update.ui_state.mode,
                    Mode::Insert,
                    "{name}"
                );
                assert!(
                    response.update.ui_state.pending_input.is_empty(),
                    "{name}"
                );
                assert_eq!(response.update.failure, None, "{name}");
                if eligible {
                    assert_eq!(
                        response.decision,
                        KeyHandlingDecision::Consume,
                        "{name}"
                    );
                    assert!(
                        matches!(
                            response.update.requests.as_slice(),
                            [PlatformRequest::ReadFieldSnapshot { .. }]
                        ),
                        "{name}"
                    );
                } else {
                    assert_eq!(
                        response.decision,
                        KeyHandlingDecision::PassThrough,
                        "{name}"
                    );
                    assert!(response.update.requests.is_empty(), "{name}");
                    assert!(
                        matches!(session.execution, FieldExecutionState::Idle),
                        "{name}"
                    );
                }
            }
        }

        #[test]
        fn modified_escape_passes_through_without_starting_entry() {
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
                let mut session = independent_session(1);

                let response = session.handle_input_key(
                    InputId(1),
                    KeyInput {
                        key: Key::Escape,
                        modifiers,
                    },
                    supported_field_facts(),
                );

                assert_eq!(response.decision, KeyHandlingDecision::PassThrough);
                assert_insert_update(&response.update, None);
                assert!(matches!(session.execution, FieldExecutionState::Idle));
            }
        }

        #[test]
        fn snapshot_failure_stays_insert_and_only_lost_target_retires() {
            for (failure, expected, retired) in [
                (
                    FieldSnapshotFailure::AcquisitionFailed,
                    FieldSessionFailure::SnapshotAcquisitionFailed,
                    false,
                ),
                (
                    FieldSnapshotFailure::TargetUnavailable,
                    FieldSessionFailure::FieldTargetUnavailable,
                    true,
                ),
            ] {
                let mut session = awaiting_entry_snapshot();
                let mut registers = Registers::new(session.config.clone());

                let reply = FieldSnapshotReply {
                    session_id: FieldSessionId(1),
                    operation_id: OperationId(0),
                    result: Err(failure),
                };
                let update =
                    session.handle_snapshot_reply(reply, &mut registers);

                assert_insert_update(&update, Some(expected));
                assert_eq!(session.is_retired(), retired);

                let retry = send_escape(&mut session);

                if retired {
                    assert_eq!(
                        retry.decision,
                        KeyHandlingDecision::PassThrough
                    );
                    assert_insert_update(&retry.update, None);
                } else {
                    assert_eq!(retry.decision, KeyHandlingDecision::Consume);
                    assert!(matches!(
                        retry.update.requests.as_slice(),
                        [PlatformRequest::ReadFieldSnapshot {
                            operation_id: OperationId(1),
                            ..
                        }]
                    ));
                }
            }
        }

        #[test]
        fn selection_end_inside_grapheme_retires_without_entering_normal() {
            let mut session = awaiting_entry_snapshot();
            let mut registers = Registers::new(session.config.clone());
            let text: Vec<u16> = "e\u{301}".encode_utf16().collect();

            let reply = FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Ok(FieldSnapshot::new(&text, 0, 1).unwrap()),
            };
            let update = session.handle_snapshot_reply(reply, &mut registers);

            assert_insert_update(
                &update,
                Some(FieldSessionFailure::InvalidPlanningContext),
            );
            assert!(session.is_retired());
        }

        #[test]
        fn refused_entry_can_retry_and_ignores_old_completion() {
            let text: Vec<u16> = "abc".encode_utf16().collect();
            let mut session = awaiting_entry_caret(&text);

            let update =
                session.handle_selection_change_reply(SelectionChangeReply {
                    session_id: FieldSessionId(1),
                    operation_id: OperationId(1),
                    outcome: SelectionChangeOutcome::RefusedBeforeChange,
                });

            assert_insert_update(
                &update,
                Some(FieldSessionFailure::SelectionChangeRefused),
            );
            assert!(!session.is_retired());
            assert!(matches!(session.execution, FieldExecutionState::Idle));

            let retry = send_escape(&mut session);
            assert!(matches!(
                retry.update.requests.as_slice(),
                [PlatformRequest::ReadFieldSnapshot {
                    operation_id: OperationId(2),
                    ..
                }]
            ));

            let stale =
                session.handle_selection_change_reply(SelectionChangeReply {
                    session_id: FieldSessionId(1),
                    operation_id: OperationId(1),
                    outcome: SelectionChangeOutcome::Finished {
                        readback: Ok(FieldSnapshot::new(&text, 1, 0).unwrap()),
                    },
                });

            assert_insert_update(&stale, None);
            assert_eq!(session.execution.operation_id(), Some(OperationId(2)));
        }

        #[test]
        fn invalid_readback_never_enters_normal() {
            let text: Vec<u16> = "abc".encode_utf16().collect();
            let changed_text: Vec<u16> = "axc".encode_utf16().collect();
            for (name, readback, expected) in [
                (
                    "wrong caret",
                    Ok(FieldSnapshot::new(&text, 2, 0).unwrap()),
                    FieldSessionFailure::SelectionReadbackMismatch,
                ),
                (
                    "changed text",
                    Ok(FieldSnapshot::new(&changed_text, 1, 0).unwrap()),
                    FieldSessionFailure::SelectionReadbackMismatch,
                ),
                (
                    "selection remains",
                    Ok(FieldSnapshot::new(&text, 1, 1).unwrap()),
                    FieldSessionFailure::SelectionReadbackMismatch,
                ),
                (
                    "unavailable",
                    Err(FieldSnapshotFailure::AcquisitionFailed),
                    FieldSessionFailure::SelectionReadbackUnavailable,
                ),
            ] {
                let mut session = awaiting_entry_caret(&text);

                let update = session.handle_selection_change_reply(
                    SelectionChangeReply {
                        session_id: FieldSessionId(1),
                        operation_id: OperationId(1),
                        outcome: SelectionChangeOutcome::Finished { readback },
                    },
                );

                assert_insert_update(&update, Some(expected));
                assert!(session.is_retired(), "{name}");

                let late_success = session.handle_selection_change_reply(
                    SelectionChangeReply {
                        session_id: FieldSessionId(1),
                        operation_id: OperationId(1),
                        outcome: SelectionChangeOutcome::Finished {
                            readback: Ok(
                                FieldSnapshot::new(&text, 1, 0).unwrap()
                            ),
                        },
                    },
                );

                assert_insert_update(&late_success, None);
            }
        }

        #[test]
        fn normal_entry_defers_keys_until_caret_confirmation() {
            let text: Vec<u16> = "abc".encode_utf16().collect();

            for awaiting_caret in [false, true] {
                let mut session = if awaiting_caret {
                    awaiting_entry_caret(&text)
                } else {
                    awaiting_entry_snapshot()
                };
                let mut registers = Registers::new(session.config.clone());
                let operation_id = session.execution.operation_id();
                if awaiting_caret {
                    let update = session.handle_selection_change_reply(
                        SelectionChangeReply {
                            session_id: FieldSessionId(1),
                            operation_id: OperationId(1),
                            outcome: SelectionChangeOutcome::Unresolved,
                        },
                    );
                    assert_insert_update(&update, None);
                }

                for (id, key) in [(2, Key::Escape), (3, Key::Character('x'))] {
                    let response = session.handle_input_key(
                        InputId(id),
                        KeyInput {
                            key,
                            modifiers: Modifiers::default(),
                        },
                        supported_field_facts(),
                    );

                    assert_eq!(response.decision, KeyHandlingDecision::Defer);
                    assert_insert_update(&response.update, None);
                    assert_eq!(session.execution.operation_id(), operation_id);
                }

                if !awaiting_caret {
                    let reply = FieldSnapshotReply {
                        session_id: FieldSessionId(1),
                        operation_id: OperationId(0),
                        result: Ok(FieldSnapshot::new(&text, 2, 0).unwrap()),
                    };
                    let planned =
                        session.handle_snapshot_reply(reply, &mut registers);

                    assert!(matches!(
                        planned.requests.as_slice(),
                        [PlatformRequest::SetSelection {
                            operation_id: OperationId(1),
                            start: Utf16Offset(1),
                            length: 0,
                            ..
                        }]
                    ));
                }

                let update = session.handle_selection_change_reply(
                    SelectionChangeReply {
                        session_id: FieldSessionId(1),
                        operation_id: OperationId(1),
                        outcome: SelectionChangeOutcome::Finished {
                            readback: Ok(
                                FieldSnapshot::new(&text, 1, 0).unwrap()
                            ),
                        },
                    },
                );

                assert_eq!(update.ui_state.mode, Mode::Normal);
                assert_eq!(update.failure, None);
                let [
                    PlatformRequest::DiscardInputs {
                        session_id: FieldSessionId(1),
                        input_ids: escape_ids,
                    },
                    PlatformRequest::DiscardInputs {
                        session_id: FieldSessionId(1),
                        input_ids: x_ids,
                    },
                    PlatformRequest::ReadFieldSnapshot {
                        session_id: FieldSessionId(1),
                        operation_id: OperationId(2),
                    },
                ] = update.requests.as_slice()
                else {
                    panic!(
                        "expected two discards then a snapshot, got {:?}",
                        update.requests
                    );
                };
                assert_eq!(escape_ids.as_slice(), &[InputId(2)]);
                assert_eq!(x_ids.as_slice(), &[InputId(3)]);
            }
        }

        #[test]
        fn wrong_session_and_operation_replies_cannot_advance_entry() {
            let text: Vec<u16> = "abc".encode_utf16().collect();
            let mut session = awaiting_entry_snapshot();
            let mut registers = Registers::new(session.config.clone());
            for (session_id, operation_id) in [
                (FieldSessionId(99), OperationId(0)),
                (FieldSessionId(1), OperationId(99)),
            ] {
                let reply = FieldSnapshotReply {
                    session_id,
                    operation_id,
                    result: Ok(FieldSnapshot::new(&text, 2, 0).unwrap()),
                };
                let update =
                    session.handle_snapshot_reply(reply, &mut registers);

                assert_insert_update(&update, None);
                assert_eq!(
                    session.execution.operation_id(),
                    Some(OperationId(0))
                );
            }

            let reply = FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Ok(FieldSnapshot::new(&text, 2, 0).unwrap()),
            };
            session.handle_snapshot_reply(reply, &mut registers);
            let reply = FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Ok(FieldSnapshot::new(&text, 0, 0).unwrap()),
            };
            let duplicate =
                session.handle_snapshot_reply(reply, &mut registers);
            assert_insert_update(&duplicate, None);

            for (session_id, operation_id) in [
                (FieldSessionId(99), OperationId(1)),
                (FieldSessionId(1), OperationId(0)),
            ] {
                let update = session.handle_selection_change_reply(
                    SelectionChangeReply {
                        session_id,
                        operation_id,
                        outcome: SelectionChangeOutcome::Finished {
                            readback: Ok(
                                FieldSnapshot::new(&text, 1, 0).unwrap()
                            ),
                        },
                    },
                );

                assert_insert_update(&update, None);
                assert_eq!(
                    session.execution.operation_id(),
                    Some(OperationId(1))
                );
            }

            let update =
                session.handle_selection_change_reply(SelectionChangeReply {
                    session_id: FieldSessionId(1),
                    operation_id: OperationId(1),
                    outcome: SelectionChangeOutcome::Finished {
                        readback: Ok(FieldSnapshot::new(&text, 1, 0).unwrap()),
                    },
                });

            assert_eq!(update.ui_state.mode, Mode::Normal);
            assert_eq!(update.failure, None);
            assert!(update.requests.is_empty());
        }
    }

    fn assert_only_discard(update: &FieldSessionUpdate, expected: InputId) {
        let [
            PlatformRequest::DiscardInputs {
                session_id,
                input_ids,
            },
        ] = update.requests.as_slice()
        else {
            panic!(
                "expected one discard request for {expected:?}, got {} requests",
                update.requests.len()
            );
        };
        assert_eq!(*session_id, FieldSessionId(1));
        assert_eq!(input_ids.as_slice(), &[expected]);
    }

    mod session_flow {
        use super::super::test_support::{
            FakeField, finish_word_motion, pending_delivery, press_char,
            queue_motion_behind_deletion,
        };
        use super::*;
        use crate::field_snapshot::FieldSnapshot;
        use crate::registers::PutSource;
        use crate::user_facing_notice::UnsupportedCommand;

        #[test]
        fn typing_replaces_the_marked_selection_in_utf16() {
            let mut field = FakeField::from_marked_text("😀|a🌱|z");
            let mut session = independent_session(1);

            assert_eq!(field.marked_text(), "😀|a🌱|z");
            let snapshot = field.snapshot();
            assert_eq!(snapshot.selection().start(), 2);
            assert_eq!(snapshot.selection().length(), 3);

            let response = field.type_char(&mut session, 1, '🍎');

            assert_eq!(response.decision, KeyHandlingDecision::PassThrough);
            assert_eq!(field.marked_text(), "😀🍎|z");
            let snapshot = field.snapshot();
            assert_eq!(snapshot.selection().start(), 4);
            assert_eq!(snapshot.selection().length(), 0);
        }

        fn normal_session() -> FieldSession {
            let mut session = independent_session(1);
            // Explicit fake-harness precondition; native activation is VIM-36.
            session.mode = Mode::Normal;
            session
        }

        fn field_with_yank(before: &str, saved: Option<&str>) -> FakeField {
            let mut field = FakeField::from_marked_text(before);
            if let Some(text) = saved {
                field.registers.write(RegisterWrite {
                    target: RegisterTarget::Default,
                    operation: RegisterOperation::Yank,
                    value: RegisterValue {
                        text: text.encode_utf16().collect(),
                        style: RegisterStyle::Characterwise,
                    },
                });
            }
            field
        }

        fn assert_unnamed_register(
            field: &FakeField,
            text: &str,
            style: RegisterStyle,
        ) {
            assert_eq!(
                field.registers.put_source(RegisterTarget::Default),
                Some(PutSource::Local(RegisterValue {
                    text: text.encode_utf16().collect(),
                    style,
                }))
            );
        }

        fn check_yank_highlight(
            session: &mut FieldSession,
            field: &mut FakeField,
            update: &mut FieldSessionUpdate,
            saved: &str,
        ) {
            if saved.is_empty() {
                return;
            }

            let highlight = update.requests.remove(0);
            let PlatformRequest::HighlightRange {
                session_id,
                start,
                length,
            } = &highlight
            else {
                panic!("expected highlight before any other requests");
            };

            assert_eq!(*session_id, session.id);
            let start = start.as_usize();
            let end = start + *length as usize;
            assert_eq!(
                &field.text[start..end],
                saved.encode_utf16().collect::<Vec<_>>()
            );

            let before = field.marked_text();
            assert!(field.execute(session, highlight).is_none());
            assert_eq!(field.marked_text(), before);
        }

        fn begin_find(session: &mut FieldSession, first_input: u64) {
            session.handle_input_key(
                InputId(first_input),
                char_input('f'),
                supported_field_facts(),
            );
            session.handle_input_key(
                InputId(first_input + 1),
                char_input('e'),
                supported_field_facts(),
            );
        }

        fn assert_unchanged_update(update: &FieldSessionUpdate) {
            assert!(update.requests.is_empty());
            assert_eq!(update.failure, None);
            assert_eq!(update.ui_state.mode, Mode::Normal);
            assert_eq!(update.ui_state.pending_input, "");
        }

        mod clipboard {
            use super::*;

            fn clipboard_session(before: &str) -> (FieldSession, FakeField) {
                let config = unnamed_plus_store();
                let mut session =
                    FieldSession::new(FieldSessionId(1), config.clone());
                session.mode = Mode::Normal;

                let mut field = FakeField::from_marked_text(before);
                field.registers = Registers::new(config);
                (session, field)
            }

            fn pending_linewise_yank()
            -> (FieldSession, FakeField, PlatformRequest) {
                let (mut session, mut field) = clipboard_session("|cat\ndog");
                field.type_char(&mut session, 1, 'y');
                let yank = field.type_char(&mut session, 2, 'y');
                let [snapshot] = yank.update.requests.try_into().unwrap();
                let mut update = field.fulfill(&mut session, snapshot);
                check_yank_highlight(
                    &mut session,
                    &mut field,
                    &mut update,
                    "cat",
                );
                let [write] = update.requests.try_into().unwrap();

                (session, field, write)
            }

            fn put_through_caret_move(
                session: &mut FieldSession,
                field: &mut FakeField,
                read: PlatformRequest,
            ) -> FieldSessionUpdate {
                assert!(matches!(read, PlatformRequest::ReadClipboard { .. }));
                let loaded = field.fulfill(session, read);
                let [snapshot] = loaded.requests.try_into().unwrap();
                assert!(matches!(
                    snapshot,
                    PlatformRequest::ReadFieldSnapshot { .. }
                ));

                let planned = field.fulfill(session, snapshot);
                let [edit] = planned.requests.try_into().unwrap();
                assert!(matches!(edit, PlatformRequest::ReplaceRange { .. }));

                let replaced = field.fulfill(session, edit);
                let [caret] = replaced.requests.try_into().unwrap();
                assert!(matches!(caret, PlatformRequest::SetSelection { .. }));
                field.fulfill(session, caret)
            }

            #[test]
            fn linewise_yank_waits_for_publication_before_a_queued_put() {
                let (mut session, mut field, write) = pending_linewise_yank();

                let put = field.type_char(&mut session, 3, 'p');

                assert_eq!(put.decision, KeyHandlingDecision::Defer);
                assert!(put.update.requests.is_empty());
                assert_eq!(field.clipboard, None);

                let resumed = field.fulfill(&mut session, write);

                assert_eq!(
                    field.clipboard,
                    Some("cat\n".encode_utf16().collect())
                );
                assert_eq!(field.marked_text(), "|cat\ndog");
                let [discard, read] = resumed.requests.try_into().unwrap();
                assert!(field.execute(&mut session, discard).is_none());
                assert!(field.retained.is_empty());

                let finished =
                    put_through_caret_move(&mut session, &mut field, read);

                assert_eq!(field.marked_text(), "cat\n|cat\ndog");
                assert_unchanged_update(&finished);
                assert!(session.execution.pending_request().is_none());
            }

            #[test]
            fn queued_dwp_reads_the_clipboard_after_the_write_reply() {
                for (success, after) in [(true, "tone| wo"), (false, "tx|ywo")]
                {
                    let (mut session, mut field) =
                        clipboard_session("|one two");
                    field.type_char(&mut session, 1, 'd');
                    let motion = field.type_char(&mut session, 2, 'w');
                    let [snapshot] = motion.update.requests.try_into().unwrap();
                    let planned = field.fulfill(&mut session, snapshot);
                    let [delete] = planned.requests.try_into().unwrap();

                    let put = field.type_char(&mut session, 3, 'p');

                    assert_eq!(put.decision, KeyHandlingDecision::Defer);
                    assert!(put.update.requests.is_empty());

                    let deleted = field.fulfill(&mut session, delete);
                    let [write] = deleted.requests.try_into().unwrap();
                    let PlatformRequest::WriteClipboard {
                        session_id,
                        operation_id,
                        ref text,
                    } = write
                    else {
                        panic!("expected only the clipboard write from dw");
                    };

                    assert_eq!(field.marked_text(), "|two");
                    assert_eq!(
                        text,
                        &"one ".encode_utf16().collect::<Vec<_>>()
                    );
                    assert_eq!(field.retained, [(InputId(3), 'p')]);

                    let resumed = if success {
                        field.fulfill(&mut session, write)
                    } else {
                        // A failed write makes no guarantees about what a read
                        // will find. Simulate another app copying "xy".
                        field.clipboard = Some("xy".encode_utf16().collect());
                        session.handle_clipboard_write_reply(
                            ClipboardWriteReply {
                                session_id,
                                operation_id,
                                success,
                            },
                        )
                    };

                    let [discard, read] = resumed.requests.try_into().unwrap();
                    assert!(field.execute(&mut session, discard).is_none());
                    let finished =
                        put_through_caret_move(&mut session, &mut field, read);

                    assert_eq!(field.marked_text(), after);
                    assert!(field.retained.is_empty());
                    assert_unchanged_update(&finished);
                }
            }

            #[test]
            fn external_copy_overrides_the_last_linewise_yank() {
                let (mut session, mut field, write) = pending_linewise_yank();
                field.fulfill(&mut session, write);
                field.clipboard = Some("xy".encode_utf16().collect());

                let put = field.type_char(&mut session, 3, 'p');
                let [read] = put.update.requests.try_into().unwrap();
                let finished =
                    put_through_caret_move(&mut session, &mut field, read);

                assert_eq!(field.marked_text(), "cx|yat\ndog");
                assert_eq!(
                    field.clipboard,
                    Some("xy".encode_utf16().collect())
                );
                assert_unchanged_update(&finished);
            }

            #[test]
            fn counted_put_reads_once_and_repeats_the_resolved_value() {
                for (key, clipboard, after) in [
                    ('p', "xy", "axyxyx|yb"),
                    ('P', "xy", "xyxyx|yab"),
                    ('p', "cat\r\n", "ab\n|cat\ncat\ncat"),
                    ('P', "cat\r\n", "|cat\ncat\ncat\nab"),
                ] {
                    let (mut session, mut field) = clipboard_session("|ab");
                    field.clipboard = Some(clipboard.encode_utf16().collect());

                    let count = field.type_char(&mut session, 1, '3');
                    assert!(count.update.requests.is_empty());

                    let put = field.type_char(&mut session, 2, key);
                    let [read] = put.update.requests.try_into().unwrap();
                    let finished =
                        put_through_caret_move(&mut session, &mut field, read);

                    assert_eq!(
                        field.marked_text(),
                        after,
                        "3{key} {clipboard:?}"
                    );
                    assert_unchanged_update(&finished);
                }
            }

            #[test]
            fn failed_read_skips_the_old_yank_and_resumes_queued_input() {
                let (mut session, mut field, write) = pending_linewise_yank();
                field.fulfill(&mut session, write);
                field.clipboard = None;

                let put = field.type_char(&mut session, 3, 'p');
                let [read] = put.update.requests.try_into().unwrap();
                let insert = field.type_char(&mut session, 4, 'i');
                assert_eq!(insert.decision, KeyHandlingDecision::Defer);

                let resumed = field.fulfill(&mut session, read);

                assert_only_discard(&resumed, InputId(4));
                assert_eq!(resumed.ui_state.mode, Mode::Insert);
                assert_eq!(resumed.failure, None);
                assert_eq!(field.marked_text(), "|cat\ndog");
                assert!(session.execution.pending_request().is_none());

                let [discard] = resumed.requests.try_into().unwrap();
                assert!(field.execute(&mut session, discard).is_none());
                assert!(field.retained.is_empty());
            }

            #[test]
            fn wrong_session_or_operation_cannot_complete_a_clipboard_read() {
                let (mut session, mut field) = clipboard_session("|ab");
                field.clipboard = Some("x".encode_utf16().collect());
                let put = field.type_char(&mut session, 1, 'p');
                let [read] = put.update.requests.try_into().unwrap();
                let PlatformRequest::ReadClipboard {
                    session_id,
                    operation_id,
                } = read
                else {
                    panic!("expected a clipboard read");
                };

                for (session_id, operation_id) in [
                    (FieldSessionId(session_id.0 + 1), operation_id),
                    (session_id, OperationId(operation_id.0 + 1)),
                ] {
                    let reply = ClipboardReadReply {
                        session_id,
                        operation_id,
                        text: Some("stale".encode_utf16().collect()),
                    };
                    let ignored = session
                        .handle_clipboard_read_reply(reply, &field.registers);

                    assert_unchanged_update(&ignored);
                }

                let finished =
                    put_through_caret_move(&mut session, &mut field, read);

                assert_eq!(field.marked_text(), "a|xb");
                assert_unchanged_update(&finished);
            }

            #[test]
            fn deletion_restores_the_column_before_writing_once() {
                let (mut session, mut field) =
                    clipboard_session("one\nt|wo\nthree");
                field.type_char(&mut session, 1, 'd');
                let command = field.type_char(&mut session, 2, 'd');
                let [snapshot] = command.update.requests.try_into().unwrap();
                let planned = field.fulfill(&mut session, snapshot);
                let [delete] = planned.requests.try_into().unwrap();

                let deleted = field.fulfill(&mut session, delete);
                let [caret] = deleted.requests.try_into().unwrap();

                assert!(matches!(caret, PlatformRequest::SetSelection { .. }));
                assert_eq!(field.marked_text(), "one\n|three");
                assert_eq!(field.clipboard, None);

                let corrected = field.fulfill(&mut session, caret);
                let [write] = corrected.requests.try_into().unwrap();
                let finished = field.fulfill(&mut session, write);

                assert_eq!(field.marked_text(), "one\nt|hree");
                assert_eq!(
                    field.clipboard,
                    Some("two\n".encode_utf16().collect())
                );
                assert_unchanged_update(&finished);
                assert!(session.execution.pending_request().is_none());
            }

            #[test]
            fn unchanged_field_after_dw_never_requests_a_clipboard_write() {
                let (mut session, mut field) = clipboard_session("|one two");
                let PlatformRequest::DeleteRange {
                    session_id,
                    operation_id,
                    ..
                } = queue_motion_behind_deletion(&mut session, &mut field)
                else {
                    panic!("expected dw to request deletion");
                };

                // Report the original field without executing the deletion.
                let failed = field.reply_to_deletion(
                    &mut session,
                    session_id,
                    operation_id,
                );

                assert_eq!(
                    failed.failure,
                    Some(FieldSessionFailure::DeletionReadbackMismatch)
                );
                assert_only_discard(&failed, InputId(3));
            }

            #[test]
            fn deleting_an_empty_line_publishes_a_newline_without_an_edit() {
                let (mut session, mut field) = clipboard_session("|");
                field.type_char(&mut session, 1, 'd');
                let command = field.type_char(&mut session, 2, 'd');
                let [snapshot] = command.update.requests.try_into().unwrap();

                let planned = field.fulfill(&mut session, snapshot);
                let [write] = planned.requests.try_into().unwrap();
                let finished = field.fulfill(&mut session, write);

                assert_eq!(field.clipboard, Some(vec![u16::from(b'\n')]));
                assert_eq!(field.marked_text(), "|");
                assert_unchanged_update(&finished);
            }

            #[test]
            fn failed_write_after_change_still_delivers_queued_typing() {
                let (mut session, mut field) = clipboard_session("|one two");
                field.type_char(&mut session, 1, 'c');
                let change = field.type_char(&mut session, 2, 'w');
                let [snapshot] = change.update.requests.try_into().unwrap();
                let planned = field.fulfill(&mut session, snapshot);
                let [delete] = planned.requests.try_into().unwrap();
                let typing = field.type_char(&mut session, 3, 'X');
                assert_eq!(typing.decision, KeyHandlingDecision::Defer);

                let deleted = field.fulfill(&mut session, delete);
                let [
                    PlatformRequest::WriteClipboard {
                        session_id,
                        operation_id,
                        text,
                    },
                ] = deleted.requests.as_slice()
                else {
                    panic!("expected only a clipboard write");
                };

                assert_eq!(text, &"one".encode_utf16().collect::<Vec<_>>());
                assert_eq!(field.marked_text(), "| two");
                assert_eq!(deleted.ui_state.mode, Mode::Insert);

                let resumed =
                    session.handle_clipboard_write_reply(ClipboardWriteReply {
                        session_id: *session_id,
                        operation_id: *operation_id,
                        success: false,
                    });
                let [delivery] = resumed.requests.try_into().unwrap();
                let finished = field.fulfill(&mut session, delivery);

                assert_eq!(resumed.failure, None);
                assert_eq!(finished.ui_state.mode, Mode::Insert);
                assert_eq!(field.marked_text(), "X| two");
                assert!(field.retained.is_empty());
                assert!(finished.requests.is_empty());
            }

            #[test]
            fn only_visual_lowercase_put_publishes_the_displaced_text() {
                for key in ['p', 'P'] {
                    let (mut session, mut field) = clipboard_session("a|bc|d");
                    session.mode = test_support::visual_mode(1, 2);
                    field.clipboard = Some("cat".encode_utf16().collect());

                    let put = field.type_char(&mut session, 1, key);
                    let [read] = put.update.requests.try_into().unwrap();
                    let corrected =
                        put_through_caret_move(&mut session, &mut field, read);

                    assert_eq!(field.marked_text(), "aca|td");
                    assert_eq!(
                        field.clipboard,
                        Some("cat".encode_utf16().collect())
                    );
                    if key == 'P' {
                        assert_unchanged_update(&corrected);
                    } else {
                        let [write] = corrected.requests.try_into().unwrap();
                        let finished = field.fulfill(&mut session, write);

                        assert_eq!(
                            field.clipboard,
                            Some("bc".encode_utf16().collect())
                        );
                        assert_unchanged_update(&finished);
                    }
                }
            }
        }

        #[test]
        fn replace_requests_a_snapshot_only_after_the_target_character() {
            for mode in [Mode::Normal, test_support::visual_mode(3, 1)] {
                let mut session = normal_session();
                session.mode = mode;
                session.preferred_column = Some(PreferredColumn::EndOfLine);
                let initial = session.ui_state();

                for (id, key, pending) in [(1, '3', "3"), (2, 'r', "3r")] {
                    let response = press_char(&mut session, id, key);

                    assert_eq!(response.decision, KeyHandlingDecision::Consume);
                    assert_eq!(response.update.ui_state.pending_input, pending);
                    assert_eq!(response.update.ui_state.mode, mode);
                    assert_eq!(response.update.failure, None);
                    assert!(response.update.requests.is_empty());
                    assert_eq!(
                        session.preferred_column,
                        Some(PreferredColumn::EndOfLine)
                    );
                }

                let response = press_char(&mut session, 3, 'x');

                assert_eq!(response.decision, KeyHandlingDecision::Consume);
                assert_eq!(response.update.ui_state, initial);
                assert_eq!(response.update.failure, None);
                assert!(matches!(
                    response.update.requests.as_slice(),
                    [PlatformRequest::ReadFieldSnapshot { .. }]
                ));
                assert_eq!(session.preferred_column, None);
            }
        }

        #[test]
        fn yank_requests_a_snapshot_only_after_the_target_is_complete() {
            for (prefix, last) in [
                ("y", 'w'),
                ("yi", 'w'),
                ("yi", '"'),
                ("yf", 'x'),
                ("2y3t", 'x'),
                ("y", 'y'),
                ("2y", 'y'),
            ] {
                let mut session = normal_session();
                let mut pending = String::new();

                for (id, key) in prefix.chars().enumerate() {
                    pending.push(key);
                    let response = press_char(&mut session, id as u64, key);

                    assert_eq!(response.update.ui_state.pending_input, pending);
                    assert_eq!(response.update.ui_state.notice, None);
                    assert!(response.update.requests.is_empty());
                }

                let response =
                    press_char(&mut session, prefix.len() as u64, last);

                assert_eq!(response.decision, KeyHandlingDecision::Consume);
                assert!(response.update.ui_state.pending_input.is_empty());
                assert_eq!(response.update.ui_state.notice, None);
                assert!(matches!(
                    response.update.requests.as_slice(),
                    [PlatformRequest::ReadFieldSnapshot { .. }]
                ));
            }
        }

        #[test]
        fn only_complete_known_unimplemented_commands_show_a_warning() {
            for (prefix, last, command) in [
                ("", 'G', UnsupportedCommand::LastLine),
                ("3", 'G', UnsupportedCommand::LastLine),
                ("g", 'g', UnsupportedCommand::FirstLine),
                ("3g", 'g', UnsupportedCommand::FirstLine),
            ] {
                let mut session = normal_session();
                let mut pending = String::new();
                for (id, key) in prefix.chars().enumerate() {
                    pending.push(key);
                    let response = press_char(&mut session, id as u64, key);

                    assert_eq!(response.update.ui_state.pending_input, pending);
                    assert_eq!(response.update.ui_state.notice, None);
                    assert!(response.update.requests.is_empty());
                }

                let response =
                    press_char(&mut session, prefix.len() as u64, last);

                assert_eq!(response.decision, KeyHandlingDecision::Consume);
                assert_unchanged_update(&response.update);
                assert_eq!(
                    response.update.ui_state.notice,
                    Some(UserFacingNotice::Warning(
                        UserFacingWarning::UnsupportedCommand { command }
                    ))
                );
                assert_eq!(session.ui_state(), response.update.ui_state);
            }
        }

        #[test]
        fn warning_survives_stale_replies_until_the_next_user_key() {
            let mut session = normal_session();
            let mut registers = Registers::new(session.config.clone());
            let warning = press_char(&mut session, 1, 'G').update.ui_state;
            assert!(warning.notice.is_some());

            let reply = FieldSnapshotReply {
                session_id: session.id,
                operation_id: OperationId(99),
                result: Err(FieldSnapshotFailure::AcquisitionFailed),
            };
            let stale = session.handle_snapshot_reply(reply, &mut registers);

            assert_eq!(stale.ui_state, warning);
            assert_eq!(session.ui_state(), warning);

            let prefix = press_char(&mut session, 2, 'f');

            assert_eq!(prefix.update.ui_state.notice, None);
            assert_eq!(prefix.update.ui_state.pending_input, "f");

            let target = press_char(&mut session, 3, 'v');

            assert_eq!(target.update.ui_state.notice, None);
            assert!(matches!(
                target.update.requests.as_slice(),
                [PlatformRequest::ReadFieldSnapshot { .. }]
            ));
        }

        #[test]
        fn escape_cancels_a_warning_prefix_and_retirement_clears_feedback() {
            let mut session = normal_session();
            assert_eq!(session.ui_state().notice, None);
            press_char(&mut session, 1, 'g');

            let cancel = session.handle_input_key(
                InputId(2),
                KeyInput {
                    key: Key::Escape,
                    modifiers: Modifiers::default(),
                },
                supported_field_facts(),
            );

            assert_unchanged_update(&cancel.update);
            assert_eq!(cancel.update.ui_state.notice, None);

            let warning = press_char(&mut session, 3, 'G');
            assert!(warning.update.ui_state.notice.is_some());

            let retired = session.retire();

            assert_eq!(retired.ui_state.notice, None);
            assert_eq!(session.ui_state().notice, None);
        }

        #[test]
        fn unknown_commands_and_invalid_continuations_are_silent() {
            for keys in
                ["?", "g?", "yv", "dG", "cv", "div", "dp", "yp", "cP", "dP"]
            {
                let mut session = normal_session();
                for (id, key) in keys.chars().enumerate() {
                    let response = press_char(&mut session, id as u64, key);

                    assert_eq!(response.update.ui_state.notice, None, "{keys}");
                    assert!(response.update.requests.is_empty());
                }
                assert!(session.ui_state().pending_input.is_empty());
            }
        }

        #[test]
        fn queued_yank_waits_for_a_fresh_snapshot_before_processing_put() {
            let mut session = normal_session();
            let mut field = FakeField::from_marked_text("|one two");
            let motion = field.type_char(&mut session, 1, 'w');
            let [snapshot] = motion.update.requests.try_into().unwrap();

            for (id, key) in [(2, 'y'), (3, 'y'), (4, 'p')] {
                let queued = field.type_char(&mut session, id, key);
                assert_eq!(queued.decision, KeyHandlingDecision::Defer);
            }

            let completed =
                finish_word_motion(&mut session, &mut field, snapshot);

            assert_eq!(completed.ui_state.notice, None);
            assert!(matches!(
                completed.requests.as_slice(),
                [
                    PlatformRequest::DiscardInputs { .. },
                    PlatformRequest::DiscardInputs { .. },
                    PlatformRequest::ReadFieldSnapshot { .. }
                ]
            ));
            assert_eq!(session.queued_inputs.len(), 1);
            assert_eq!(session.queued_inputs[0].id, InputId(4));
        }

        #[test]
        fn only_the_last_queued_command_can_warn() {
            for (keys, pending, warning) in [
                ("gg", "", Some(UnsupportedCommand::FirstLine)),
                ("Gf", "f", None),
                ("Gi", "", None),
                ("G?", "", None),
                ("Ggg", "", Some(UnsupportedCommand::FirstLine)),
                ("ggG", "", Some(UnsupportedCommand::LastLine)),
            ] {
                let mut session = normal_session();
                let mut field = FakeField::from_marked_text("|one two");
                let motion = field.type_char(&mut session, 1, 'w');
                let [snapshot] = motion.update.requests.try_into().unwrap();
                for (id, key) in keys.chars().enumerate() {
                    let queued =
                        field.type_char(&mut session, id as u64 + 2, key);
                    assert_eq!(queued.decision, KeyHandlingDecision::Defer);
                    assert_eq!(queued.update.ui_state.notice, None);
                }

                let completed =
                    finish_word_motion(&mut session, &mut field, snapshot);

                let expected = warning.map(|command| {
                    UserFacingNotice::Warning(
                        UserFacingWarning::UnsupportedCommand { command },
                    )
                });
                assert_eq!(completed.ui_state.notice, expected, "{keys}");
                assert_eq!(completed.ui_state.pending_input, pending);
                assert_eq!(session.ui_state(), completed.ui_state);
                for request in completed.requests {
                    assert!(field.execute(&mut session, request).is_none());
                }
                assert!(field.retained.is_empty());
            }
        }

        fn escape(session: &mut FieldSession, id: u64) -> KeyResponse {
            session.handle_input_key(
                InputId(id),
                KeyInput {
                    key: Key::Escape,
                    modifiers: Modifiers::default(),
                },
                supported_field_facts(),
            )
        }

        mod visual_mode {
            use super::*;

            fn fulfill_one(
                session: &mut FieldSession,
                field: &mut FakeField,
                update: FieldSessionUpdate,
            ) -> FieldSessionUpdate {
                assert_eq!(update.failure, None);
                let [request] = update.requests.try_into().unwrap();
                field.fulfill(session, request)
            }

            fn enter_visual(field: &mut FakeField) -> FieldSession {
                let mut session = normal_session();
                let origin = Utf16Offset(field.snapshot().selection().start());

                let entry = field.type_char(&mut session, 1, 'v');
                assert_eq!(entry.decision, KeyHandlingDecision::Consume);
                assert_eq!(entry.update.ui_state.mode, Mode::Normal);
                assert_eq!(entry.update.ui_state.notice, None);

                let plan = fulfill_one(&mut session, field, entry.update);
                assert_eq!(plan.ui_state.mode, Mode::Normal);

                let entered = fulfill_one(&mut session, field, plan);
                assert_eq!(entered.failure, None);
                assert!(entered.requests.is_empty());
                assert_eq!(
                    entered.ui_state.mode,
                    Mode::Visual(VisualSelection::at(origin))
                );
                session
            }

            #[test]
            fn v_selects_one_grapheme_and_escape_waits_for_verified_collapse() {
                for (before, selected) in [
                    ("|one two", "|o|ne two"),
                    ("a|😀b", "a|😀|b"),
                    ("ab\n|e\u{301}f", "ab\n|e\u{301}|f"),
                ] {
                    let mut field = FakeField::from_marked_text(before);
                    let mut session = enter_visual(&mut field);
                    let visual = session.ui_state().mode;
                    assert_eq!(field.marked_text(), selected);

                    let exit = escape(&mut session, 2);
                    assert_eq!(exit.decision, KeyHandlingDecision::Consume);
                    assert_eq!(exit.update.ui_state.mode, visual);

                    let plan =
                        fulfill_one(&mut session, &mut field, exit.update);
                    assert_eq!(plan.ui_state.mode, visual);
                    assert_eq!(field.marked_text(), selected);

                    let exited = fulfill_one(&mut session, &mut field, plan);
                    assert_unchanged_update(&exited);
                    assert_eq!(field.marked_text(), before);
                }
            }

            #[test]
            fn v_exits_visual_at_the_active_cursor_after_verified_collapse() {
                for (motion, after) in [
                    (None, "one |two three"),
                    (Some('w'), "one two |three"),
                    (Some('b'), "|one two three"),
                ] {
                    let mut field =
                        FakeField::from_marked_text("one |two three");
                    let mut session = enter_visual(&mut field);
                    if let Some(key) = motion {
                        let response = field.type_char(&mut session, 2, key);
                        let plan = fulfill_one(
                            &mut session,
                            &mut field,
                            response.update,
                        );
                        let moved = fulfill_one(&mut session, &mut field, plan);
                        assert_eq!(moved.failure, None);
                    }

                    let visual = session.ui_state().mode;
                    assert!(matches!(visual, Mode::Visual(_)));
                    let exit = field.type_char(&mut session, 3, 'v');
                    assert_eq!(exit.decision, KeyHandlingDecision::Consume);
                    assert_eq!(exit.update.ui_state.mode, visual);

                    let plan =
                        fulfill_one(&mut session, &mut field, exit.update);
                    assert_eq!(plan.ui_state.mode, visual);

                    let exited = fulfill_one(&mut session, &mut field, plan);
                    assert_unchanged_update(&exited);
                    assert_eq!(field.marked_text(), after);
                }
            }

            #[test]
            fn v_as_a_find_target_keeps_visual_mode_active() {
                let mut field =
                    FakeField::from_marked_text("one |two three velvet");
                let mut session = enter_visual(&mut field);
                type_visual_prefix(&mut session, &mut field, 2, "f");

                let target = field.type_char(&mut session, 3, 'v');
                let plan = fulfill_one(&mut session, &mut field, target.update);
                let moved = fulfill_one(&mut session, &mut field, plan);

                assert_eq!(moved.failure, None);
                assert!(moved.ui_state.pending_input.is_empty());
                assert!(matches!(moved.ui_state.mode, Mode::Visual(_)));
                assert_eq!(field.marked_text(), "one |two three v|elvet");
            }

            #[test]
            fn visual_entry_rejects_a_caret_inside_a_grapheme() {
                let mut session = normal_session();
                let mut field = FakeField::from_marked_text("e|\u{301}x");

                let entry = field.type_char(&mut session, 1, 'v');
                let update =
                    fulfill_one(&mut session, &mut field, entry.update);

                assert_eq!(
                    update.failure,
                    Some(FieldSessionFailure::InvalidPlanningContext)
                );
                assert!(update.requests.is_empty());
                assert!(session.is_retired());
            }

            fn type_visual_prefix(
                session: &mut FieldSession,
                field: &mut FakeField,
                first_id: u64,
                prefix: &str,
            ) {
                let visual = session.ui_state().mode;
                let mut pending = String::new();

                for (id, key) in (first_id..).zip(prefix.chars()) {
                    let response = field.type_char(session, id, key);
                    pending.push(key);

                    assert_eq!(response.decision, KeyHandlingDecision::Consume);
                    assert_eq!(response.update.failure, None);
                    assert!(response.update.requests.is_empty());
                    assert_eq!(response.update.ui_state.mode, visual);
                    assert_eq!(response.update.ui_state.pending_input, pending);
                }
            }

            #[test]
            fn visual_find_and_till_move_only_the_active_endpoint() {
                for (before, prefix, selected, cursor) in [
                    ("|a,b,c,d,e", "f", "|a,|b,c,d,e", 1),
                    ("|a,b,c,d,e", "2f", "|a,b,|c,d,e", 3),
                    ("|a,b,c,d,e", "2t", "|a,b|,c,d,e", 2),
                    ("a,b,c,d,|e", "2F", "a,b,c|,d,e|", 5),
                    ("a,b,c,d,|e", "2T", "a,b,c,|d,e|", 6),
                    ("|a😀,z", "t", "|a😀|,z", 1),
                ] {
                    let mut field = FakeField::from_marked_text(before);
                    let mut session = enter_visual(&mut field);
                    let visual = session.ui_state().mode;
                    let Mode::Visual(selection) = visual else {
                        unreachable!()
                    };
                    type_visual_prefix(&mut session, &mut field, 2, prefix);

                    let target = field.type_char(&mut session, 4, ',');
                    assert_eq!(target.decision, KeyHandlingDecision::Consume);
                    assert!(target.update.ui_state.pending_input.is_empty());
                    let plan =
                        fulfill_one(&mut session, &mut field, target.update);
                    assert_eq!(plan.ui_state.mode, visual);

                    let moved = fulfill_one(&mut session, &mut field, plan);

                    assert_eq!(moved.failure, None);
                    assert!(moved.requests.is_empty());
                    assert_eq!(field.marked_text(), selected, "{prefix},");
                    assert_eq!(
                        moved.ui_state.mode,
                        Mode::Visual(
                            selection.with_cursor(Utf16Offset(cursor))
                        ),
                        "{prefix},"
                    );
                }
            }

            #[test]
            fn escape_cancels_find_or_replace_before_exiting_visual() {
                for prefix in ["f", "2f", "F", "t", "T", "r", "2r"] {
                    let mut field = FakeField::from_marked_text("|a,b");
                    let mut session = enter_visual(&mut field);
                    let visual = session.ui_state();
                    type_visual_prefix(&mut session, &mut field, 2, prefix);

                    let canceled = escape(&mut session, 4);

                    assert_eq!(canceled.decision, KeyHandlingDecision::Consume);
                    assert_eq!(canceled.update.failure, None);
                    assert!(canceled.update.requests.is_empty());
                    assert_eq!(canceled.update.ui_state, visual);
                    assert_eq!(field.marked_text(), "|a|,b");

                    let exit = escape(&mut session, 5);
                    let plan =
                        fulfill_one(&mut session, &mut field, exit.update);
                    let exited = fulfill_one(&mut session, &mut field, plan);

                    assert_unchanged_update(&exited);
                    assert_eq!(field.marked_text(), "|a,b");
                }
            }

            #[test]
            fn failed_visual_find_preserves_the_selection_without_wrapping() {
                for (prefix, target) in [("f", 'z'), ("4f", ','), ("t", 'z')] {
                    let mut field =
                        FakeField::from_marked_text("|a,b,c,d,e\nz,");
                    let mut session = enter_visual(&mut field);
                    let right = field.type_char(&mut session, 2, 'l');
                    let plan =
                        fulfill_one(&mut session, &mut field, right.update);
                    let moved = fulfill_one(&mut session, &mut field, plan);
                    assert_eq!(field.marked_text(), "|a,|b,c,d,e\nz,");
                    type_visual_prefix(&mut session, &mut field, 3, prefix);

                    let target = field.type_char(&mut session, 5, target);
                    let missed =
                        fulfill_one(&mut session, &mut field, target.update);

                    assert_eq!(missed.failure, None);
                    assert!(missed.requests.is_empty());
                    assert_eq!(missed.ui_state, moved.ui_state);
                    assert_eq!(field.marked_text(), "|a,|b,c,d,e\nz,");
                }
            }

            fn check_visual_steps(
                before: &str,
                steps: &[(&str, &str, u64, u64)],
            ) {
                let mut field = FakeField::from_marked_text(before);
                let mut session = enter_visual(&mut field);
                let mut id = 2;

                for &(keys, selected, anchor, cursor) in steps {
                    let initial = session.ui_state().mode;
                    let expected = VisualSelection::at(Utf16Offset(anchor))
                        .with_cursor(Utf16Offset(cursor));

                    let mut prefix = keys.chars();
                    let key = prefix.next_back().unwrap();
                    type_visual_prefix(
                        &mut session,
                        &mut field,
                        id,
                        prefix.as_str(),
                    );
                    id += prefix.count() as u64;
                    let motion = field.type_char(&mut session, id, key);
                    id += 1;

                    assert_eq!(motion.decision, KeyHandlingDecision::Consume);
                    assert!(motion.update.ui_state.pending_input.is_empty());

                    let plan =
                        fulfill_one(&mut session, &mut field, motion.update);
                    assert_eq!(plan.ui_state.mode, initial);

                    let expanded = fulfill_one(&mut session, &mut field, plan);
                    assert_eq!(expanded.failure, None);
                    assert!(expanded.requests.is_empty());
                    assert_eq!(
                        expanded.ui_state.mode,
                        Mode::Visual(expected),
                        "{keys} on {before:?}"
                    );
                    assert_eq!(
                        field.marked_text(),
                        selected,
                        "{keys} on {before:?}"
                    );
                }
            }

            #[test]
            fn visual_inner_word_expands_both_endpoints_after_confirmation() {
                for (before, keys, selected, anchor, cursor) in [
                    ("foo b|ar baz", "iw", "foo |bar| baz", 4, 6),
                    ("foo b|ar baz", "2iw", "foo |bar |baz", 4, 7),
                    ("foo:|:bar", "iw", "foo|::|bar", 3, 4),
                    ("a |  b", "iw", "a|   |b", 1, 3),
                    ("a😀|😀b", "iw", "a|😀😀|b", 1, 3),
                    ("c|afe\u{301}", "iw", "|cafe\u{301}|", 0, 3),
                ] {
                    check_visual_steps(
                        before,
                        &[(keys, selected, anchor, cursor)],
                    );
                }
            }

            #[test]
            fn repeated_visual_inner_word_counts_the_intervening_space() {
                check_visual_steps(
                    "foo b|ar baz",
                    &[
                        ("iw", "foo |bar| baz", 4, 6),
                        ("iw", "foo |bar |baz", 4, 7),
                        ("iw", "foo |bar baz|", 4, 10),
                    ],
                );
            }

            #[test]
            fn visual_inner_word_advances_past_a_whole_emoji() {
                check_visual_steps(
                    "a😀|😀::baz",
                    &[
                        ("iw", "a|😀😀|::baz", 1, 3),
                        ("iw", "a|😀😀::|baz", 1, 6),
                    ],
                );
            }

            #[test]
            fn counted_visual_inner_word_extends_by_the_full_count() {
                check_visual_steps(
                    "foo b|ar baz",
                    &[
                        ("iw", "foo |bar| baz", 4, 6),
                        ("2iw", "foo |bar baz|", 4, 10),
                    ],
                );
            }

            #[test]
            fn visual_inner_word_keeps_an_anchor_inside_the_word() {
                check_visual_steps(
                    "foo b|ar baz",
                    &[
                        ("l", "foo b|ar| baz", 5, 6),
                        ("iw", "foo b|ar |baz", 5, 7),
                        ("iw", "foo b|ar baz|", 5, 10),
                    ],
                );
            }

            #[test]
            fn visual_inner_word_extends_across_lines_and_counts_indentation() {
                check_visual_steps(
                    "foo b|ar\nbaz",
                    &[
                        ("iw", "foo |bar|\nbaz", 4, 6),
                        ("iw", "foo |bar\nbaz|", 4, 10),
                    ],
                );

                check_visual_steps(
                    "foo b|ar\r\n  baz",
                    &[
                        ("iw", "foo |bar|\r\n  baz", 4, 6),
                        ("iw", "foo |bar\r\n  |baz", 4, 10),
                        ("iw", "foo |bar\r\n  baz|", 4, 13),
                    ],
                );
            }

            #[test]
            fn backward_visual_inner_word_preserves_the_anchor_on_repetition() {
                check_visual_steps(
                    "foo b|ar baz",
                    &[
                        ("h", "foo |ba|r baz", 5, 4),
                        ("iw", "foo| ba|r baz", 5, 3),
                        ("iw", "|foo ba|r baz", 5, 0),
                    ],
                );
            }

            #[test]
            fn backward_visual_inner_word_counts_the_partial_word_first() {
                check_visual_steps(
                    "foo ba|r baz",
                    &[
                        ("h", "foo b|ar| baz", 6, 5),
                        ("2iw", "foo| bar| baz", 6, 3),
                    ],
                );
            }

            #[test]
            fn backward_visual_inner_word_consumes_a_whole_emoji_run() {
                check_visual_steps(
                    "foo😀😀b|ar",
                    &[
                        ("h", "foo😀😀|ba|r", 8, 7),
                        ("iw", "foo|😀😀ba|r", 8, 3),
                    ],
                );
            }

            #[test]
            fn backward_visual_inner_word_crosses_crlf_after_indentation() {
                check_visual_steps(
                    "foo\r\n  b|ar",
                    &[
                        ("h", "foo\r\n  |ba|r", 8, 7),
                        ("iw", "foo\r\n|  ba|r", 8, 5),
                        ("iw", "|foo\r\n  ba|r", 8, 0),
                    ],
                );
            }

            #[test]
            fn backward_visual_inner_word_stops_on_an_empty_line() {
                check_visual_steps(
                    "foo\n\nb|ar",
                    &[
                        ("h", "foo\n\n|ba|r", 6, 5),
                        ("iw", "foo\n|\nba|r", 6, 4),
                        ("iw", "|foo\n\nba|r", 6, 0),
                    ],
                );
            }

            #[test]
            fn visual_inner_word_keeps_the_cursor_on_an_empty_line() {
                let mut field = FakeField::from_marked_text("one\n|\ntwo");
                let mut session = enter_visual(&mut field);
                let initial = session.ui_state().mode;

                type_visual_prefix(&mut session, &mut field, 2, "i");
                let word = field.type_char(&mut session, 3, 'w');
                let plan = fulfill_one(&mut session, &mut field, word.update);
                let completed = fulfill_one(&mut session, &mut field, plan);

                assert_eq!(completed.failure, None);
                assert!(completed.requests.is_empty());
                assert_eq!(completed.ui_state.mode, initial);
                assert_eq!(field.marked_text(), "one\n|\n|two");
            }

            #[test]
            fn visual_inner_quote_selects_the_contents_without_delimiters() {
                check_visual_steps(
                    r#"a "b|ar" z"#,
                    &[("i\"", r#"a "|bar|" z"#, 3, 5)],
                );
                check_visual_steps(
                    "a 'b|ar' z",
                    &[("i'", "a '|bar|' z", 3, 5)],
                );
                check_visual_steps(
                    "a “b|😀r” z",
                    &[("i\"", "a “|b😀r|” z", 3, 6)],
                );
            }

            #[test]
            fn visual_inner_quote_moves_the_anchor_of_a_forward_selection() {
                check_visual_steps(
                    r#"a "b|ar" z"#,
                    &[
                        ("l", r#"a "b|ar|" z"#, 4, 5),
                        ("i\"", r#"a "|bar|" z"#, 3, 5),
                    ],
                );
                check_visual_steps(
                    "a 'b|ar' z",
                    &[("l", "a 'b|ar|' z", 4, 5), ("i'", "a '|bar|' z", 3, 5)],
                );
            }

            #[test]
            fn visual_inner_quote_preserves_a_backward_selection() {
                check_visual_steps(
                    r#"a "b|ar" z"#,
                    &[
                        ("h", r#"a "|ba|r" z"#, 4, 3),
                        ("i\"", r#"a "|bar|" z"#, 5, 3),
                    ],
                );
                check_visual_steps(
                    "a 'b|ar' z",
                    &[("h", "a '|ba|r' z", 4, 3), ("i'", "a '|bar|' z", 5, 3)],
                );
            }

            #[test]
            fn repeated_visual_inner_quote_includes_the_delimiters() {
                check_visual_steps(
                    r#"a "b|ar" z"#,
                    &[
                        ("i\"", r#"a "|bar|" z"#, 3, 5),
                        ("i\"", r#"a |"bar"| z"#, 2, 6),
                    ],
                );
                check_visual_steps(
                    "a 'b|ar' z",
                    &[("i'", "a '|bar|' z", 3, 5), ("i'", "a |'bar'| z", 2, 6)],
                );
            }

            #[test]
            fn repeated_visual_inner_quote_keeps_backward_direction() {
                check_visual_steps(
                    r#"a "b|ar" z"#,
                    &[
                        ("h", r#"a "|ba|r" z"#, 4, 3),
                        ("i\"", r#"a "|bar|" z"#, 5, 3),
                        ("i\"", r#"a |"bar"| z"#, 6, 2),
                    ],
                );
            }

            #[test]
            fn repeated_visual_inner_quote_extends_to_the_next_pair() {
                check_visual_steps(
                    r#"a "b|ar" "baz" z"#,
                    &[
                        ("i\"", r#"a "|bar|" "baz" z"#, 3, 5),
                        ("i\"", r#"a |"bar"| "baz" z"#, 2, 6),
                        ("i\"", r#"a |"bar" "baz|" z"#, 2, 11),
                        ("i\"", r#"a |"bar" "baz|" z"#, 2, 11),
                    ],
                );
            }

            #[test]
            fn repeated_visual_inner_quote_extends_to_the_previous_pair() {
                check_visual_steps(
                    "a 'bar' 'b|az' z",
                    &[
                        ("h", "a 'bar' '|ba|z' z", 10, 9),
                        ("i'", "a 'bar' '|baz|' z", 11, 9),
                        ("i'", "a 'bar' |'baz'| z", 12, 8),
                        ("i'", "a '|bar' 'baz'| z", 12, 3),
                        ("i'", "a '|bar' 'baz'| z", 12, 3),
                    ],
                );
            }

            #[test]
            fn counted_visual_inner_quote_includes_the_next_closing_quote() {
                check_visual_steps(
                    r#"a "b|ar" "baz" z"#,
                    &[
                        ("2i\"", r#"a |"bar"| "baz" z"#, 2, 6),
                        ("2i\"", r#"a |"bar" "baz"| z"#, 2, 12),
                    ],
                );
            }

            #[test]
            fn visual_inner_quote_ignores_pairs_on_neighboring_lines() {
                for (before, motion, quote, selected) in [
                    ("a |\"bar\"\n\"baz\"", 'l', '"', "a |\"bar\"|\n\"baz\""),
                    ("'baz'\na 'bar|'", 'h', '\'', "'baz'\na |'bar'|"),
                ] {
                    let mut field = FakeField::from_marked_text(before);
                    let mut session = enter_visual(&mut field);
                    type_visual_prefix(&mut session, &mut field, 2, "4");
                    let moved = field.type_char(&mut session, 3, motion);
                    let plan =
                        fulfill_one(&mut session, &mut field, moved.update);
                    let completed = fulfill_one(&mut session, &mut field, plan);
                    assert_eq!(completed.failure, None);
                    assert_eq!(field.marked_text(), selected);

                    type_visual_prefix(&mut session, &mut field, 4, "i");
                    let response = field.type_char(&mut session, 5, quote);
                    let missed =
                        fulfill_one(&mut session, &mut field, response.update);

                    assert_eq!(missed.failure, None);
                    assert!(missed.requests.is_empty());
                    assert_eq!(missed.ui_state, completed.ui_state);
                    assert_eq!(field.marked_text(), selected);
                }
            }

            #[test]
            fn repeated_visual_inner_backtick_extends_to_the_next_pair() {
                check_visual_steps(
                    "a `b|ar` `baz` z",
                    &[
                        ("i`", "a `|bar|` `baz` z", 3, 5),
                        ("i`", "a |`bar`| `baz` z", 2, 6),
                        ("i`", "a |`bar` `baz|` z", 2, 11),
                    ],
                );
            }

            #[test]
            fn counted_visual_inner_backtick_includes_only_the_pair() {
                check_visual_steps(
                    "a `b|ar` `baz` z",
                    &[("2i`", "a |`bar`| `baz` z", 2, 6)],
                );
            }

            #[test]
            fn visual_inner_quote_recognizes_manually_selected_contents() {
                check_visual_steps(
                    "a 'ba|r' z",
                    &[("2h", "a '|bar|' z", 5, 3), ("i'", "a |'bar'| z", 6, 2)],
                );
            }

            #[test]
            fn counted_visual_inner_quote_includes_only_the_pair() {
                check_visual_steps(
                    r#"a "b|ar" z"#,
                    &[("2i\"", r#"a |"bar"| z"#, 2, 6)],
                );
                check_visual_steps(
                    "a 'b|ar' z",
                    &[("h", "a '|ba|r' z", 4, 3), ("2i'", "a |'bar'| z", 6, 2)],
                );
            }

            #[test]
            fn visual_inner_quote_preserves_multiline_selections() {
                for (before, motion, quote) in [
                    ("a \"b|ar\"\na \"baz\"", 'j', '"'),
                    ("a 'bar'\na 'b|az'", 'k', '\''),
                ] {
                    let mut field = FakeField::from_marked_text(before);
                    let mut session = enter_visual(&mut field);
                    let moved = field.type_char(&mut session, 2, motion);
                    let plan =
                        fulfill_one(&mut session, &mut field, moved.update);
                    let completed = fulfill_one(&mut session, &mut field, plan);
                    assert_eq!(completed.failure, None);
                    let selected = field.marked_text();

                    type_visual_prefix(&mut session, &mut field, 3, "i");
                    let response = field.type_char(&mut session, 4, quote);
                    let missed =
                        fulfill_one(&mut session, &mut field, response.update);

                    assert_eq!(missed.failure, None);
                    assert!(missed.requests.is_empty());
                    assert_eq!(missed.ui_state, completed.ui_state);
                    assert_eq!(field.marked_text(), selected);
                }
            }

            #[test]
            fn missing_visual_inner_quote_keeps_the_selection_after_snapshot() {
                for (quote, before) in [
                    ('\'', "a|bc"),
                    ('"', "a|bc"),
                    ('\'', "a 'b|ar\nz'"),
                    ('"', "a \"b|ar\nz\""),
                    ('`', "a `b|ar\nz`"),
                ] {
                    let mut field = FakeField::from_marked_text(before);
                    let mut session = enter_visual(&mut field);
                    let initial = session.ui_state();
                    let selected = field.marked_text();

                    type_visual_prefix(&mut session, &mut field, 2, "i");
                    let response = field.type_char(&mut session, 3, quote);
                    assert_eq!(response.decision, KeyHandlingDecision::Consume);
                    assert!(response.update.ui_state.pending_input.is_empty());

                    let missed =
                        fulfill_one(&mut session, &mut field, response.update);

                    assert_eq!(missed.failure, None);
                    assert!(missed.requests.is_empty());
                    assert_eq!(missed.ui_state, initial);
                    assert_eq!(field.marked_text(), selected);
                }
            }

            #[test]
            fn word_motions_shrink_and_reverse_around_the_visual_anchor() {
                let mut field = FakeField::from_marked_text("one |two three");
                let mut session = enter_visual(&mut field);
                let anchor = VisualSelection::at(Utf16Offset(4));

                for (id, key, cursor, selected) in [
                    (2, 'w', 8, "one |two t|hree"),
                    (3, 'b', 4, "one |t|wo three"),
                    (4, 'b', 0, "|one t|wo three"),
                ] {
                    let before = session.ui_state().mode;
                    let motion = field.type_char(&mut session, id, key);
                    assert_eq!(motion.decision, KeyHandlingDecision::Consume);

                    let plan =
                        fulfill_one(&mut session, &mut field, motion.update);
                    assert_eq!(plan.ui_state.mode, before);

                    let moved = fulfill_one(&mut session, &mut field, plan);
                    assert_eq!(moved.failure, None);
                    assert!(moved.requests.is_empty());
                    assert_eq!(
                        moved.ui_state.mode,
                        Mode::Visual(anchor.with_cursor(Utf16Offset(cursor)))
                    );
                    assert_eq!(field.marked_text(), selected);
                }
            }

            #[test]
            fn visual_e_advances_to_each_word_end_inclusively() {
                let mut field =
                    FakeField::from_marked_text("|one... cafe\u{301}");
                let mut session = enter_visual(&mut field);

                for (id, selected) in [
                    (2, "|one|... cafe\u{301}"),
                    (3, "|one...| cafe\u{301}"),
                    (4, "|one... cafe\u{301}|"),
                ] {
                    let motion = field.type_char(&mut session, id, 'e');
                    let plan =
                        fulfill_one(&mut session, &mut field, motion.update);
                    let moved = fulfill_one(&mut session, &mut field, plan);

                    assert_eq!(moved.failure, None);
                    assert!(matches!(moved.ui_state.mode, Mode::Visual(_)));
                    assert_eq!(field.marked_text(), selected);
                }
            }

            #[test]
            fn visual_cursor_distinguishes_the_last_grapheme_from_eof() {
                // Each motion highlights "one". Only the cursor differs.
                for (count, key, cursor, after_h) in [
                    (None, 'e', 2, "|on|e"),
                    (Some('2'), 'e', 3, "|one|"),
                    (None, 'w', 3, "|one|"),
                    (Some('4'), 'w', 3, "|one|"),
                    (None, '$', 3, "|one|"),
                    (Some('2'), 'l', 2, "|on|e"),
                    (Some('3'), 'l', 3, "|one|"),
                ] {
                    let mut field = FakeField::from_marked_text("|one");
                    let mut session = enter_visual(&mut field);
                    if let Some(digit) = count {
                        let prefix = field.type_char(&mut session, 2, digit);
                        assert!(prefix.update.requests.is_empty());
                    }

                    let motion = field.type_char(&mut session, 3, key);
                    let plan =
                        fulfill_one(&mut session, &mut field, motion.update);
                    let moved = fulfill_one(&mut session, &mut field, plan);

                    assert_eq!(moved.failure, None);
                    assert_eq!(field.marked_text(), "|one|");
                    assert_eq!(
                        moved.ui_state.mode,
                        Mode::Visual(
                            VisualSelection::at(Utf16Offset(0))
                                .with_cursor(Utf16Offset(cursor))
                        ),
                        "count {count:?}, motion {key}"
                    );

                    let left = field.type_char(&mut session, 4, 'h');
                    let plan =
                        fulfill_one(&mut session, &mut field, left.update);
                    let moved = fulfill_one(&mut session, &mut field, plan);

                    assert_eq!(moved.failure, None);
                    assert_eq!(field.marked_text(), after_h);
                }
            }

            #[test]
            fn visual_escape_returns_to_the_last_grapheme_on_the_line() {
                for (before, key, selected, after) in [
                    ("|a😀", '$', "|a😀|", "a|😀"),
                    ("on|e\ntwo", 'l', "on|e\n|two", "on|e\ntwo"),
                    ("|one\r\ntwo", '$', "|one\r\n|two", "on|e\r\ntwo"),
                    ("on|e", 'e', "on|e|", "on|e"),
                ] {
                    let mut field = FakeField::from_marked_text(before);
                    let mut session = enter_visual(&mut field);

                    let motion = field.type_char(&mut session, 2, key);
                    let plan =
                        fulfill_one(&mut session, &mut field, motion.update);
                    let moved = fulfill_one(&mut session, &mut field, plan);

                    assert_eq!(moved.failure, None);
                    assert_eq!(field.marked_text(), selected);

                    let exit = escape(&mut session, 3);
                    let plan =
                        fulfill_one(&mut session, &mut field, exit.update);
                    let exited = fulfill_one(&mut session, &mut field, plan);

                    assert_unchanged_update(&exited);
                    assert_eq!(field.marked_text(), after);
                }
            }

            #[test]
            fn visual_h_and_zero_extend_left_within_the_current_line() {
                for (before, key, selected, after) in [
                    ("a😀|bc", 'h', "a|😀b|c", "a|😀bc"),
                    ("one\n  a|bc", '0', "one\n|  ab|c", "one\n|  abc"),
                    ("one\n|abc", 'h', "one\n|a|bc", "one\n|abc"),
                    ("one\n|abc", '0', "one\n|a|bc", "one\n|abc"),
                ] {
                    let mut field = FakeField::from_marked_text(before);
                    let mut session = enter_visual(&mut field);

                    let motion = field.type_char(&mut session, 2, key);
                    assert_eq!(motion.decision, KeyHandlingDecision::Consume);
                    let plan =
                        fulfill_one(&mut session, &mut field, motion.update);
                    let moved = fulfill_one(&mut session, &mut field, plan);

                    assert_eq!(moved.failure, None);
                    assert!(matches!(moved.ui_state.mode, Mode::Visual(_)));
                    assert_eq!(field.marked_text(), selected);

                    let exit = escape(&mut session, 3);
                    let plan =
                        fulfill_one(&mut session, &mut field, exit.update);
                    let exited = fulfill_one(&mut session, &mut field, plan);

                    assert_unchanged_update(&exited);
                    assert_eq!(field.marked_text(), after);
                }
            }

            #[test]
            fn visual_zero_extends_a_pending_count_for_h() {
                let mut field = FakeField::from_marked_text("0123456789a|bc");
                let mut session = enter_visual(&mut field);

                for (id, key, pending) in [(2, '1', "1"), (3, '0', "10")] {
                    let prefix = field.type_char(&mut session, id, key);

                    assert_eq!(prefix.update.ui_state.pending_input, pending);
                    assert!(prefix.update.requests.is_empty());
                }

                let motion = field.type_char(&mut session, 4, 'h');
                let plan = fulfill_one(&mut session, &mut field, motion.update);
                let moved = fulfill_one(&mut session, &mut field, plan);

                assert_eq!(moved.failure, None);
                assert!(moved.ui_state.pending_input.is_empty());
                assert_eq!(field.marked_text(), "0|123456789ab|c");
            }

            #[test]
            fn visual_j_and_k_restore_the_column_across_a_short_line() {
                let mut field = FakeField::from_marked_text("abc|de\nx\nABCDE");
                let mut session = enter_visual(&mut field);

                for (id, key, selected) in [
                    (2, 'j', "abc|de\nx\n|ABCDE"),
                    (3, 'j', "abc|de\nx\nABCD|E"),
                    (4, 'k', "abc|de\nx\n|ABCDE"),
                    (5, 'k', "abc|d|e\nx\nABCDE"),
                ] {
                    let motion = field.type_char(&mut session, id, key);
                    assert_eq!(motion.decision, KeyHandlingDecision::Consume);
                    let plan =
                        fulfill_one(&mut session, &mut field, motion.update);
                    let moved = fulfill_one(&mut session, &mut field, plan);

                    assert_eq!(moved.failure, None);
                    assert!(moved.requests.is_empty());
                    assert!(matches!(moved.ui_state.mode, Mode::Visual(_)));
                    assert_eq!(field.marked_text(), selected);
                }
            }

            #[test]
            fn visual_k_preserves_the_column_across_an_empty_line() {
                let mut field = FakeField::from_marked_text("abcde\n\nABC|DE");
                let mut session = enter_visual(&mut field);

                for (id, selected) in
                    [(2, "abcde\n|\nABCD|E"), (3, "abc|de\n\nABCD|E")]
                {
                    let motion = field.type_char(&mut session, id, 'k');
                    let plan =
                        fulfill_one(&mut session, &mut field, motion.update);
                    let moved = fulfill_one(&mut session, &mut field, plan);

                    assert_eq!(moved.failure, None);
                    assert_eq!(field.marked_text(), selected);
                }

                let exit = escape(&mut session, 4);
                let plan = fulfill_one(&mut session, &mut field, exit.update);
                let exited = fulfill_one(&mut session, &mut field, plan);

                assert_unchanged_update(&exited);
                assert_eq!(field.marked_text(), "abc|de\n\nABCDE");
            }

            #[test]
            fn counted_visual_motions_respect_line_and_grapheme_boundaries() {
                for (before, key, selected, after) in [
                    (
                        "abc|de\r\nx\r\nABCDE",
                        'j',
                        "abc|de\r\nx\r\nABCD|E",
                        "abcde\r\nx\r\nABC|DE",
                    ),
                    (
                        "x\nabcde\nABC|DE",
                        'k',
                        "x|\nabcde\nABCD|E",
                        "|x\nabcde\nABCDE",
                    ),
                    ("|one", '$', "|o|ne", "|one"),
                    ("|one\n\ntwo", '$', "|one\n\n|two", "one\n|\ntwo"),
                    ("on|e\ntwo", 'l', "on|e\n|two", "on|e\ntwo"),
                    (
                        "|one\nae\u{301}\nb",
                        '$',
                        "|one\nae\u{301}\n|b",
                        "one\na|e\u{301}\nb",
                    ),
                    (
                        "|one\n\ntwo three",
                        'e',
                        "|one\n\ntwo| three",
                        "one\n\ntw|o three",
                    ),
                    (
                        "|one two\ne\u{301}lan four",
                        'w',
                        "|one two\ne\u{301}|lan four",
                        "one two\n|e\u{301}lan four",
                    ),
                    (
                        "one two\ne\u{301}lan |four",
                        'b',
                        "one |two\ne\u{301}lan f|our",
                        "one |two\ne\u{301}lan four",
                    ),
                ] {
                    let mut field = FakeField::from_marked_text(before);
                    let mut session = enter_visual(&mut field);

                    let count = field.type_char(&mut session, 2, '2');
                    assert_eq!(count.decision, KeyHandlingDecision::Consume);
                    assert!(count.update.requests.is_empty());
                    assert_eq!(count.update.ui_state.pending_input, "2");

                    let motion = field.type_char(&mut session, 3, key);
                    assert!(motion.update.ui_state.pending_input.is_empty());
                    let plan =
                        fulfill_one(&mut session, &mut field, motion.update);
                    let moved = fulfill_one(&mut session, &mut field, plan);

                    assert_eq!(moved.failure, None);
                    assert!(matches!(moved.ui_state.mode, Mode::Visual(_)));
                    assert_eq!(field.marked_text(), selected);

                    let exit = escape(&mut session, 4);
                    let plan =
                        fulfill_one(&mut session, &mut field, exit.update);
                    let exited = fulfill_one(&mut session, &mut field, plan);

                    assert_unchanged_update(&exited);
                    assert_eq!(field.marked_text(), after);
                }
            }

            #[test]
            fn exiting_visual_clears_the_count_before_the_next_motion() {
                for key in [Key::Escape, Key::Character('v')] {
                    let mut field =
                        FakeField::from_marked_text("|one two three");
                    let mut session = enter_visual(&mut field);
                    let count = field.type_char(&mut session, 2, '2');
                    assert_eq!(count.update.ui_state.pending_input, "2");

                    let exit = session.handle_input_key(
                        InputId(3),
                        KeyInput {
                            key,
                            modifiers: Modifiers::default(),
                        },
                        supported_field_facts(),
                    );
                    let plan =
                        fulfill_one(&mut session, &mut field, exit.update);
                    let exited = fulfill_one(&mut session, &mut field, plan);
                    assert_unchanged_update(&exited);

                    let motion = field.type_char(&mut session, 4, 'w');
                    let plan =
                        fulfill_one(&mut session, &mut field, motion.update);
                    let moved = fulfill_one(&mut session, &mut field, plan);

                    assert_unchanged_update(&moved);
                    assert_eq!(field.marked_text(), "one |two three");
                }
            }

            #[test]
            fn queued_word_motion_starts_at_the_verified_visual_cursor() {
                let mut field = FakeField::from_marked_text("|one two three");
                let mut session = enter_visual(&mut field);
                let first = field.type_char(&mut session, 2, 'w');
                let plan = fulfill_one(&mut session, &mut field, first.update);

                let second = field.type_char(&mut session, 3, 'w');
                assert_eq!(second.decision, KeyHandlingDecision::Defer);
                assert!(second.update.requests.is_empty());

                let moved = fulfill_one(&mut session, &mut field, plan);
                assert_eq!(moved.failure, None);
                assert_eq!(field.marked_text(), "|one t|wo three");

                let [discard, snapshot] = moved.requests.try_into().unwrap();
                assert!(field.execute(&mut session, discard).is_none());
                assert!(field.retained.is_empty());

                let plan = field.fulfill(&mut session, snapshot);
                let moved = fulfill_one(&mut session, &mut field, plan);

                assert_eq!(moved.failure, None);
                assert!(moved.requests.is_empty());
                assert_eq!(field.marked_text(), "|one two t|hree");
            }

            #[test]
            fn visual_yank_saves_text_and_waits_for_verified_collapse() {
                for (motion, before, saved, after) in [
                    ("", "|one two", "o", "|one two"),
                    ("w", "|one two", "one t", "|one two"),
                    ("b", "one |two", "one t", "|one two"),
                    ("4l", "|one two", "one t", "|one two"),
                    ("$", "|one\ntwo", "one\n", "|one\ntwo"),
                    ("$", "o|ne\r\ntwo", "ne\r\n", "o|ne\r\ntwo"),
                    ("j", "|one\ntwo", "one\nt", "|one\ntwo"),
                    ("", "abc|", "", "abc|"),
                ] {
                    let mut field = FakeField::from_marked_text(before);
                    let mut session = enter_visual(&mut field);
                    let mut id = 2;

                    for key in motion.chars() {
                        let response = field.type_char(&mut session, id, key);
                        assert_eq!(
                            response.decision,
                            KeyHandlingDecision::Consume
                        );
                        id += 1;

                        let mut update = response.update;
                        while !update.requests.is_empty() {
                            update =
                                fulfill_one(&mut session, &mut field, update);
                        }
                        assert_eq!(update.failure, None);
                    }

                    let visual = session.ui_state().mode;
                    assert!(matches!(visual, Mode::Visual(_)));

                    let yank = field.type_char(&mut session, id, 'y');
                    assert_eq!(yank.decision, KeyHandlingDecision::Consume);
                    let mut plan =
                        fulfill_one(&mut session, &mut field, yank.update);

                    check_yank_highlight(
                        &mut session,
                        &mut field,
                        &mut plan,
                        saved,
                    );
                    assert_unnamed_register(
                        &field,
                        saved,
                        RegisterStyle::Characterwise,
                    );
                    assert_eq!(plan.ui_state.mode, visual);
                    assert!(matches!(
                        plan.requests.as_slice(),
                        [PlatformRequest::SetSelection { length: 0, .. }]
                    ));

                    let finished = fulfill_one(&mut session, &mut field, plan);

                    assert_eq!(finished.failure, None);
                    assert!(finished.requests.is_empty());
                    assert_eq!(finished.ui_state.mode, Mode::Normal);
                    assert_eq!(
                        field.marked_text(),
                        after,
                        "v{motion}y on {before:?}"
                    );
                    assert!(session.execution.pending_request().is_none());
                }
            }

            fn run_visual_operator(
                keys: &str,
                before: &str,
                expected_mode: Mode,
            ) -> FakeField {
                let mut field = FakeField::from_marked_text(before);
                let mut session = normal_session();

                for (id, key) in (1..).zip(keys.chars()) {
                    let response = field.type_char(&mut session, id, key);
                    assert_eq!(response.decision, KeyHandlingDecision::Consume);

                    let mut update = response.update;
                    while !update.requests.is_empty() {
                        update = fulfill_one(&mut session, &mut field, update);
                    }
                    assert_eq!(update.failure, None, "{keys} on {before:?}");
                }

                assert_eq!(session.ui_state().mode, expected_mode, "{keys}");
                assert!(session.ui_state().pending_input.is_empty());
                field
            }

            #[test]
            fn visual_operators_delete_the_selection_in_either_direction() {
                for (keys, before, after, mode) in [
                    ("vwd", "one |two three", "one |hree", Mode::Normal),
                    ("vwx", "one |two three", "one |hree", Mode::Normal),
                    ("vwc", "one |two three", "one |hree", Mode::Insert),
                    ("vbd", "one |two three", "|wo three", Mode::Normal),
                    ("vbc", "one |two three", "|wo three", Mode::Insert),
                    ("v$d", "one |two\nthree", "one |three", Mode::Normal),
                    ("v$c", "|one\ntwo", "|two", Mode::Insert),
                    ("vd", "ab|c", "a|b", Mode::Normal),
                    ("vc", "ab|c", "ab|", Mode::Insert),
                ] {
                    let field = run_visual_operator(keys, before, mode);

                    assert_eq!(field.marked_text(), after, "{keys}");
                }
            }

            #[test]
            fn visual_d_deletes_whole_lines_at_the_active_column() {
                for (keys, before, after, saved) in [
                    ("vlD", "o|ne\nabcdef", "ab|cdef", "one"),
                    ("vhD", "o|ne\nabcdef", "|abcdef", "one"),
                    ("v2D", "o|ne\nabcdef", "a|bcdef", "one"),
                    ("vj0D", "  o|ne\ntwo\nabcdef", "|abcdef", "  one\ntwo"),
                    ("vklD", "  one\nt|wo\nabcdef", "ab|cdef", "  one\ntwo"),
                    ("vD", "one\n|\ntwo", "one\n|two", ""),
                    ("vD", "one\nt|wo", "o|ne", "two"),
                    ("vD", "o|ne", "|", "one"),
                ] {
                    let field = run_visual_operator(keys, before, Mode::Normal);

                    assert_eq!(
                        field.marked_text(),
                        after,
                        "{keys} on {before:?}"
                    );
                    assert_unnamed_register(
                        &field,
                        saved,
                        RegisterStyle::Linewise,
                    );
                }
            }

            #[test]
            fn visual_d_after_dollar_lands_at_the_end_of_the_surviving_line() {
                let field =
                    run_visual_operator("v$D", "o|ne\nabcdef", Mode::Normal);

                assert_eq!(field.marked_text(), "abcde|f");
                assert_unnamed_register(&field, "one", RegisterStyle::Linewise);
            }

            #[test]
            fn visual_c_keeps_the_first_lines_indent_in_either_direction() {
                for (keys, before, after, saved) in [
                    ("v2C", "  o|ne\nabcdef", "  |\nabcdef", "  one"),
                    ("v$C", "  o|ne\nabcdef", "  |\nabcdef", "  one"),
                    ("vjC", "  o|ne\ntwo\nabcdef", "  |\nabcdef", "  one\ntwo"),
                    ("vkC", "  one\nt|wo\nabcdef", "  |\nabcdef", "  one\ntwo"),
                ] {
                    let field = run_visual_operator(keys, before, Mode::Insert);

                    assert_eq!(
                        field.marked_text(),
                        after,
                        "{keys} on {before:?}"
                    );
                    assert_unnamed_register(
                        &field,
                        saved,
                        RegisterStyle::Linewise,
                    );
                }
            }

            #[test]
            fn visual_c_on_an_empty_line_collapses_the_selection() {
                let field =
                    run_visual_operator("vC", "one\n|\ntwo", Mode::Insert);

                assert_eq!(field.marked_text(), "one\n|\ntwo");
                assert_unnamed_register(&field, "", RegisterStyle::Linewise);
            }

            #[test]
            fn visual_c_on_indentation_alone_saves_the_whole_line() {
                let field =
                    run_visual_operator("vC", "one\n | \ntwo", Mode::Insert);

                assert_eq!(field.marked_text(), "one\n  |\ntwo");
                assert_unnamed_register(&field, "  ", RegisterStyle::Linewise);
            }

            #[test]
            fn counted_visual_operators_wait_for_verified_deletion() {
                for (key, mode) in [
                    ('d', Mode::Normal),
                    ('x', Mode::Normal),
                    ('c', Mode::Insert),
                ] {
                    let mut field = FakeField::from_marked_text("a|👩‍💻bc");
                    let mut session = enter_visual(&mut field);
                    let visual = session.ui_state().mode;

                    let count = field.type_char(&mut session, 2, '2');
                    assert!(count.update.requests.is_empty());
                    assert_eq!(count.update.ui_state.pending_input, "2");

                    let command = field.type_char(&mut session, 3, key);
                    assert!(command.update.ui_state.pending_input.is_empty());
                    assert_eq!(command.update.ui_state.mode, visual);

                    let plan =
                        fulfill_one(&mut session, &mut field, command.update);
                    assert_eq!(plan.ui_state.mode, visual);
                    assert_eq!(field.marked_text(), "a|👩‍💻|bc");
                    assert!(matches!(
                        plan.requests.as_slice(),
                        [PlatformRequest::DeleteRange {
                            start: Utf16Offset(1),
                            length: 5,
                            ..
                        }]
                    ));

                    let finished = fulfill_one(&mut session, &mut field, plan);

                    assert_eq!(finished.failure, None);
                    assert!(finished.requests.is_empty());
                    assert_eq!(finished.ui_state.mode, mode);
                    assert_eq!(field.marked_text(), "a|bc");
                }
            }

            #[test]
            fn visual_commands_reject_a_changed_native_selection() {
                for key in ['w', 'd', 'D', 'x', 'c', 'C'] {
                    let mut field = FakeField::from_marked_text("|one two");
                    let mut session = enter_visual(&mut field);
                    let command = field.type_char(&mut session, 2, key);

                    field = FakeField::from_marked_text("one |t|wo");
                    let update =
                        fulfill_one(&mut session, &mut field, command.update);

                    assert_eq!(
                        update.failure,
                        Some(FieldSessionFailure::InvalidPlanningContext)
                    );
                    assert!(session.is_retired());
                    assert!(update.requests.is_empty());
                    assert_eq!(field.marked_text(), "one |t|wo");
                }
            }

            #[test]
            fn unsupported_visual_undo_leaves_selection_unchanged() {
                let mut field = FakeField::from_marked_text("a|bc");
                let mut session = enter_visual(&mut field);
                let visual = session.ui_state();

                let response = field.type_char(&mut session, 2, 'u');

                assert_eq!(response.decision, KeyHandlingDecision::Consume);
                assert_eq!(response.update.ui_state, visual);
                assert!(response.update.requests.is_empty());
                assert_eq!(field.marked_text(), "a|b|c");
            }

            fn check_queued_visual_exit(key: Key) {
                let mut session = normal_session();
                let mut field = FakeField::from_marked_text("a|bc");
                let entry = field.type_char(&mut session, 1, 'v');

                let exit = session.handle_input_key(
                    InputId(2),
                    KeyInput {
                        key,
                        modifiers: Modifiers::default(),
                    },
                    supported_field_facts(),
                );
                assert_eq!(exit.decision, KeyHandlingDecision::Defer);
                assert!(exit.update.requests.is_empty());

                let plan = fulfill_one(&mut session, &mut field, entry.update);
                let entered = fulfill_one(&mut session, &mut field, plan);

                assert_eq!(field.marked_text(), "a|b|c");
                assert!(matches!(entered.ui_state.mode, Mode::Visual(_)));
                let [discard, snapshot] = entered.requests.try_into().unwrap();
                assert!(matches!(
                    discard,
                    PlatformRequest::DiscardInputs { input_ids, .. }
                        if input_ids == [InputId(2)]
                ));

                let collapse = field.fulfill(&mut session, snapshot);
                let exited = fulfill_one(&mut session, &mut field, collapse);

                assert_unchanged_update(&exited);
                assert_eq!(field.marked_text(), "a|bc");
            }

            #[test]
            fn escape_queued_during_entry_runs_in_visual_mode() {
                check_queued_visual_exit(Key::Escape);
            }

            #[test]
            fn second_v_queued_during_entry_exits_visual_mode() {
                check_queued_visual_exit(Key::Character('v'));
            }

            #[test]
            fn escape_respects_an_already_collapsed_caret() {
                for (before, observed) in [("|", "|"), ("|one two", "one |two")]
                {
                    let mut field = FakeField::from_marked_text(before);
                    let mut session = enter_visual(&mut field);
                    field = FakeField::from_marked_text(observed);

                    let exit = escape(&mut session, 2);
                    let exited =
                        fulfill_one(&mut session, &mut field, exit.update);

                    assert_unchanged_update(&exited);
                    assert_eq!(field.marked_text(), observed);
                }
            }

            #[test]
            fn failed_exit_snapshot_keeps_visual_mode_and_allows_retry() {
                let mut field = FakeField::from_marked_text("a|bc");
                let mut session = enter_visual(&mut field);
                let mut registers = Registers::new(session.config.clone());
                let visual = session.ui_state().mode;

                let exit = escape(&mut session, 2);
                let [
                    PlatformRequest::ReadFieldSnapshot {
                        session_id,
                        operation_id,
                    },
                ] = exit.update.requests.as_slice()
                else {
                    panic!("expected a fresh snapshot on Escape");
                };
                let reply = FieldSnapshotReply {
                    session_id: *session_id,
                    operation_id: *operation_id,
                    result: Err(FieldSnapshotFailure::AcquisitionFailed),
                };
                let failed =
                    session.handle_snapshot_reply(reply, &mut registers);

                assert_eq!(
                    failed.failure,
                    Some(FieldSessionFailure::SnapshotAcquisitionFailed)
                );
                assert_eq!(failed.ui_state.mode, visual);
                assert!(failed.requests.is_empty());
                assert_eq!(field.marked_text(), "a|b|c");

                let retry = escape(&mut session, 3);
                let plan = fulfill_one(&mut session, &mut field, retry.update);
                let exited = fulfill_one(&mut session, &mut field, plan);

                assert_unchanged_update(&exited);
                assert_eq!(field.marked_text(), "a|bc");
            }

            #[test]
            fn escape_retires_without_overwriting_a_different_selection() {
                for changed in ["|o|ne two", "one |tw|o", "|a|"] {
                    let mut field = FakeField::from_marked_text("one |two");
                    let mut session = enter_visual(&mut field);
                    field = FakeField::from_marked_text(changed);

                    let exit = escape(&mut session, 2);
                    let update =
                        fulfill_one(&mut session, &mut field, exit.update);

                    assert_eq!(
                        update.failure,
                        Some(FieldSessionFailure::InvalidPlanningContext)
                    );
                    assert!(session.is_retired());
                    assert!(update.requests.is_empty());
                    assert_eq!(field.marked_text(), changed);
                }
            }
        }

        mod insert_placement {
            use super::*;

            #[test]
            fn typing_waits_for_the_verified_caret() {
                for (key, before, after) in [
                    ('a', "a|😀b", "a😀x|b"),
                    ('a', "|e\u{301}\r\ncd", "e\u{301}x|\r\ncd"),
                    ('A', "ab\nc|de\r\nf", "ab\ncdex|\r\nf"),
                    ('A', "|abc", "abcx|"),
                    ('I', "ab\n \tc|de", "ab\n \tx|cde"),
                    ('I', "|   \nabc", "   x|\nabc"),
                ] {
                    let mut session = normal_session();
                    let mut field = FakeField::from_marked_text(before);

                    let command = field.type_char(&mut session, 1, key);
                    let queued = field.type_char(&mut session, 2, 'x');

                    assert_eq!(command.decision, KeyHandlingDecision::Consume);
                    assert_eq!(command.update.ui_state.mode, Mode::Normal);
                    assert_eq!(queued.decision, KeyHandlingDecision::Defer);
                    let [snapshot] =
                        command.update.requests.try_into().unwrap();
                    let planned = field.fulfill(&mut session, snapshot);

                    assert_eq!(planned.ui_state.mode, Mode::Normal);
                    assert_eq!(field.marked_text(), before);
                    let [caret] = planned.requests.try_into().unwrap();
                    assert!(matches!(
                        caret,
                        PlatformRequest::SetSelection { length: 0, .. }
                    ));

                    let verified = field.fulfill(&mut session, caret);

                    assert_eq!(verified.ui_state.mode, Mode::Insert);
                    assert_eq!(verified.failure, None);
                    let [delivery] = verified.requests.try_into().unwrap();
                    let finished = field.fulfill(&mut session, delivery);

                    assert_eq!(
                        field.marked_text(),
                        after,
                        "{key} on {before:?}"
                    );
                    assert!(field.retained.is_empty());
                    assert_eq!(finished.failure, None);
                    assert!(finished.requests.is_empty());
                }
            }

            #[test]
            fn matching_caret_skips_the_move_and_releases_typing() {
                for (key, before, after) in [
                    ('a', "ab\n|\r\ncd", "ab\nx|\r\ncd"),
                    ('A', "|", "x|"),
                    ('I', "  |cat", "  x|cat"),
                ] {
                    let mut session = normal_session();
                    let mut field = FakeField::from_marked_text(before);
                    let command = field.type_char(&mut session, 1, key);
                    let [snapshot] =
                        command.update.requests.try_into().unwrap();
                    let queued = field.type_char(&mut session, 2, 'x');
                    assert_eq!(queued.decision, KeyHandlingDecision::Defer);

                    let entered = field.fulfill(&mut session, snapshot);

                    assert_eq!(entered.ui_state.mode, Mode::Insert);
                    let [delivery] = entered.requests.try_into().unwrap();
                    assert!(matches!(
                        delivery,
                        PlatformRequest::DeliverInputs { .. }
                    ));
                    let finished = field.fulfill(&mut session, delivery);

                    assert_eq!(
                        field.marked_text(),
                        after,
                        "{key} on {before:?}"
                    );
                    assert_eq!(finished.failure, None);
                    assert!(finished.requests.is_empty());
                }
            }

            #[test]
            fn refused_move_stays_normal_and_discards_typing() {
                let mut session = normal_session();
                let mut field = FakeField::from_marked_text("|abc");
                let command = field.type_char(&mut session, 1, 'A');
                let [snapshot] = command.update.requests.try_into().unwrap();
                let planned = field.fulfill(&mut session, snapshot);
                let [
                    PlatformRequest::SetSelection {
                        session_id,
                        operation_id,
                        ..
                    },
                ] = planned.requests.as_slice()
                else {
                    panic!("expected a caret move");
                };
                let queued = field.type_char(&mut session, 2, 'x');
                assert_eq!(queued.decision, KeyHandlingDecision::Defer);

                let refused = session.handle_selection_change_reply(
                    SelectionChangeReply {
                        session_id: *session_id,
                        operation_id: *operation_id,
                        outcome: SelectionChangeOutcome::RefusedBeforeChange,
                    },
                );

                assert_eq!(refused.ui_state.mode, Mode::Normal);
                assert_eq!(
                    refused.failure,
                    Some(FieldSessionFailure::SelectionChangeRefused)
                );
                assert_only_discard(&refused, InputId(2));
                assert_eq!(field.marked_text(), "|abc");
            }
        }

        mod open_line {
            use super::*;

            fn insert_newline_with_queued_typing(
                session: &mut FieldSession,
                field: &mut FakeField,
                key: char,
            ) -> FieldSessionUpdate {
                let command = field.type_char(session, 1, key);
                let queued = field.type_char(session, 2, 'x');

                assert_eq!(command.decision, KeyHandlingDecision::Consume);
                assert_eq!(command.update.ui_state.mode, Mode::Normal);
                assert_eq!(queued.decision, KeyHandlingDecision::Defer);

                let [snapshot] = command.update.requests.try_into().unwrap();
                let planned = field.fulfill(session, snapshot);

                assert_eq!(planned.ui_state.mode, Mode::Normal);
                let [edit] = planned.requests.try_into().unwrap();
                assert!(matches!(
                    edit,
                    PlatformRequest::ReplaceRange { length: 0, .. }
                ));

                field.fulfill(session, edit)
            }

            #[test]
            fn typing_lands_after_the_copied_indentation() {
                for (key, before, after) in [
                    ('o', "o|ne\ntwo", "one\nx|\ntwo"),
                    ('O', "one\nt|wo", "one\nx|\ntwo"),
                    ('o', " |\tcat", " \tcat\n \tx|"),
                    ('O', " |\tcat", " \tx|\n \tcat"),
                    ('o', "|", "\nx|"),
                    ('O', "|", "x|\n"),
                    ('o', "a\r\n  b|c\r\nd", "a\r\n  bc\n  x|\r\nd"),
                    ('O', "a\n  | \nend", "a\n   x|\n   \nend"),
                ] {
                    let mut session = normal_session();
                    let mut field = FakeField::from_marked_text(before);
                    let edited = insert_newline_with_queued_typing(
                        &mut session,
                        &mut field,
                        key,
                    );

                    let entered = if key == 'O' {
                        assert_eq!(edited.ui_state.mode, Mode::Normal);
                        let [caret] = edited.requests.try_into().unwrap();
                        assert!(matches!(
                            caret,
                            PlatformRequest::SetSelection { length: 0, .. }
                        ));
                        field.fulfill(&mut session, caret)
                    } else {
                        edited
                    };

                    assert_eq!(entered.ui_state.mode, Mode::Insert);
                    let [delivery] = entered.requests.try_into().unwrap();
                    let finished = field.fulfill(&mut session, delivery);

                    assert_eq!(
                        field.marked_text(),
                        after,
                        "{key} on {before:?}"
                    );
                    assert!(field.retained.is_empty());
                    assert_eq!(finished.failure, None);
                    assert!(finished.requests.is_empty());
                }
            }

            #[test]
            fn refused_move_above_discards_typing_on_the_original_line() {
                let mut session = normal_session();
                let mut field = FakeField::from_marked_text("a|bc");
                let edited = insert_newline_with_queued_typing(
                    &mut session,
                    &mut field,
                    'O',
                );
                let [
                    PlatformRequest::SetSelection {
                        session_id,
                        operation_id,
                        ..
                    },
                ] = edited.requests.as_slice()
                else {
                    panic!("expected a move to the new line");
                };

                let refused = session.handle_selection_change_reply(
                    SelectionChangeReply {
                        session_id: *session_id,
                        operation_id: *operation_id,
                        outcome: SelectionChangeOutcome::RefusedBeforeChange,
                    },
                );

                assert_eq!(refused.ui_state.mode, Mode::Normal);
                assert_eq!(
                    refused.failure,
                    Some(FieldSessionFailure::SelectionChangeRefused)
                );
                assert_only_discard(&refused, InputId(2));
                assert_eq!(field.marked_text(), "\n|abc");
            }

            #[test]
            fn single_line_fields_consume_both_keys_without_a_snapshot() {
                let mut session = normal_session();
                let mut field = FakeField::from_marked_text("a|bc");
                field.facts.is_multiline = false;

                for (id, key) in [(1, 'o'), (2, 'O')] {
                    let response = field.type_char(&mut session, id, key);

                    assert_eq!(response.decision, KeyHandlingDecision::Consume);
                    assert_unchanged_update(&response.update);
                    assert_eq!(field.marked_text(), "a|bc");
                }
            }
        }

        #[test]
        fn escape_enters_normal_only_after_verified_selection_change() {
            let mut session = independent_session(1);
            let mut field = FakeField::from_marked_text("ab|c");

            let response = session.handle_input_key(
                InputId(1),
                KeyInput {
                    key: Key::Escape,
                    modifiers: Modifiers::default(),
                },
                supported_field_facts(),
            );

            assert_eq!(response.decision, KeyHandlingDecision::Consume);
            assert_eq!(response.update.failure, None);
            assert_eq!(response.update.ui_state.mode, Mode::Insert);
            assert!(response.update.ui_state.pending_input.is_empty());
            assert_eq!(session.ui_state().mode, Mode::Insert);
            assert!(matches!(
                response.update.requests.as_slice(),
                [PlatformRequest::ReadFieldSnapshot {
                    session_id: FieldSessionId(1),
                    operation_id: OperationId(0),
                }]
            ));

            let update = field.fulfill(
                &mut session,
                response.update.requests.into_iter().next().unwrap(),
            );

            assert_eq!(update.failure, None);
            assert_eq!(update.ui_state.mode, Mode::Insert);
            assert!(update.ui_state.pending_input.is_empty());
            assert_eq!(session.ui_state().mode, Mode::Insert);
            assert_eq!(field.marked_text(), "ab|c");
            assert!(matches!(
                update.requests.as_slice(),
                [PlatformRequest::SetSelection {
                    session_id: FieldSessionId(1),
                    operation_id: OperationId(1),
                    start: Utf16Offset(1),
                    length: 0,
                }]
            ));

            let update = field.fulfill(
                &mut session,
                update.requests.into_iter().next().unwrap(),
            );

            assert_eq!(field.marked_text(), "a|bc");
            assert_unchanged_update(&update);
            assert_eq!(session.ui_state().mode, Mode::Normal);
            assert!(matches!(session.execution, FieldExecutionState::Idle));
        }

        #[test]
        fn escape_find_i_then_insert_and_host_typing_complete_mode_loop() {
            let mut session = independent_session(1);
            let mut field = FakeField::from_marked_text("a|bic");

            let response = session.handle_input_key(
                InputId(1),
                KeyInput {
                    key: Key::Escape,
                    modifiers: Modifiers::default(),
                },
                supported_field_facts(),
            );
            assert_eq!(response.decision, KeyHandlingDecision::Consume);
            let update = field.fulfill(
                &mut session,
                response.update.requests.into_iter().next().unwrap(),
            );
            let update = field.fulfill(
                &mut session,
                update.requests.into_iter().next().unwrap(),
            );

            assert_unchanged_update(&update);
            assert_eq!(field.marked_text(), "|abic");

            let prefix = session.handle_input_key(
                InputId(2),
                char_input('f'),
                supported_field_facts(),
            );

            assert_eq!(prefix.decision, KeyHandlingDecision::Consume);
            assert_eq!(prefix.update.ui_state.mode, Mode::Normal);
            assert_eq!(prefix.update.ui_state.pending_input, "f");
            assert_eq!(prefix.update.failure, None);
            assert!(prefix.update.requests.is_empty());

            let find = session.handle_input_key(
                InputId(3),
                char_input('i'),
                supported_field_facts(),
            );

            assert_eq!(find.decision, KeyHandlingDecision::Consume);
            assert_eq!(find.update.ui_state.mode, Mode::Normal);
            assert!(matches!(
                find.update.requests.as_slice(),
                [PlatformRequest::ReadFieldSnapshot { .. }]
            ));

            let update = field.fulfill(
                &mut session,
                find.update.requests.into_iter().next().unwrap(),
            );
            let update = field.fulfill(
                &mut session,
                update.requests.into_iter().next().unwrap(),
            );

            assert_unchanged_update(&update);
            assert_eq!(field.marked_text(), "ab|ic");

            let insert = session.handle_input_key(
                InputId(4),
                char_input('i'),
                supported_field_facts(),
            );

            assert_eq!(insert.decision, KeyHandlingDecision::Consume);
            assert_eq!(insert.update.ui_state.mode, Mode::Insert);
            assert!(insert.update.ui_state.pending_input.is_empty());
            assert!(insert.update.requests.is_empty());
            assert_eq!(insert.update.failure, None);
            assert_eq!(session.ui_state().mode, Mode::Insert);
            assert!(matches!(session.execution, FieldExecutionState::Idle));
            assert_eq!(field.marked_text(), "ab|ic");

            // Rust passes typing through; the host performs text insertion.
            for (index, character) in "fix".chars().enumerate() {
                let response = session.handle_input_key(
                    InputId(5 + index as u64),
                    char_input(character),
                    supported_field_facts(),
                );

                assert_eq!(response.decision, KeyHandlingDecision::PassThrough);
                assert_eq!(response.update.ui_state.mode, Mode::Insert);
                assert!(response.update.ui_state.pending_input.is_empty());
                assert!(response.update.requests.is_empty());
                assert_eq!(response.update.failure, None);
            }
        }

        #[test]
        fn busy_normal_key_is_deferred() {
            let mut session = normal_session();
            let mut field = FakeField::from_marked_text("|one two three");

            let first = session.handle_input_key(
                InputId(1),
                char_input('w'),
                supported_field_facts(),
            );
            let second = session.handle_input_key(
                InputId(2),
                char_input('w'),
                supported_field_facts(),
            );

            assert_eq!(first.decision, KeyHandlingDecision::Consume);
            assert_eq!(second.decision, KeyHandlingDecision::Defer);
            assert!(second.update.requests.is_empty());

            let snapshot = first
                .update
                .requests
                .into_iter()
                .next()
                .expect("first w should request a snapshot");
            let after_first =
                finish_word_motion(&mut session, &mut field, snapshot);

            assert_eq!(field.marked_text(), "one |two three");
            let [discard, next_snapshot] = after_first.requests.try_into()
                .unwrap_or_else(|requests: Vec<_>| panic!(
                    "expected a discard and a snapshot after the first w, got {} requests",
                    requests.len()
                ));
            let PlatformRequest::DiscardInputs { input_ids, .. } = discard
            else {
                panic!(
                    "expected to release the second w's retained event first"
                );
            };
            assert_eq!(input_ids, [InputId(2)]);
            assert!(
                matches!(
                    next_snapshot,
                    PlatformRequest::ReadFieldSnapshot { .. }
                ),
                "expected a fresh snapshot for the second w"
            );

            let after_second =
                finish_word_motion(&mut session, &mut field, next_snapshot);

            assert_eq!(field.marked_text(), "one two |three");
            assert!(
                after_second.requests.is_empty(),
                "both motions should be finished"
            );
        }

        #[test]
        fn failed_command_snapshot_discards_queued_motion_and_allows_retry() {
            let mut session = normal_session();
            let mut registers = Registers::new(session.config.clone());
            let first = press_char(&mut session, 1, 'w');
            let [
                PlatformRequest::ReadFieldSnapshot {
                    session_id,
                    operation_id,
                },
            ] = first.update.requests.as_slice()
            else {
                panic!("expected a snapshot request for the first w");
            };

            let queued = press_char(&mut session, 2, 'w');

            assert_eq!(queued.decision, KeyHandlingDecision::Defer);
            assert!(queued.update.requests.is_empty());

            let reply = FieldSnapshotReply {
                session_id: *session_id,
                operation_id: *operation_id,
                result: Err(FieldSnapshotFailure::AcquisitionFailed),
            };
            let update = session.handle_snapshot_reply(reply, &mut registers);

            assert_eq!(
                update.failure,
                Some(FieldSessionFailure::SnapshotAcquisitionFailed)
            );
            assert_only_discard(&update, InputId(2));
            assert_eq!(update.ui_state.mode, Mode::Normal);

            let retry = press_char(&mut session, 3, 'w');

            assert_eq!(retry.decision, KeyHandlingDecision::Consume);
            assert!(matches!(
                retry.update.requests.as_slice(),
                [PlatformRequest::ReadFieldSnapshot {
                    session_id: id,
                    operation_id: next,
                }] if id == session_id && next != operation_id
            ));
        }

        #[test]
        fn no_match_snapshot_reply_drains_queued_normal_key() {
            let mut session = normal_session();
            let mut field = FakeField::from_marked_text("|one two");

            // We queue up `fzw`.
            //   - fz will not find a z char, so it will do nothing
            //   - the w should drain from the queue and fire normally, moving
            //     the cursor to 'two'
            let prefix = session.handle_input_key(
                InputId(1),
                char_input('f'),
                supported_field_facts(),
            );
            let find = session.handle_input_key(
                InputId(2),
                char_input('z'),
                supported_field_facts(),
            );
            let queued_word = session.handle_input_key(
                InputId(2),
                char_input('w'),
                supported_field_facts(),
            );

            assert!(prefix.update.requests.is_empty());
            assert_eq!(queued_word.decision, KeyHandlingDecision::Defer);

            let snapshot = find
                .update
                .requests
                .into_iter()
                .next()
                .expect("fz should request a snapshot");
            let after_find = field.fulfill(&mut session, snapshot);

            assert_eq!(field.marked_text(), "|one two");
            assert_eq!(
                after_find.requests.len(),
                2,
                "a missed find should release the queued w and request its snapshot"
            );
        }

        #[test]
        fn drains_queued_count_and_word_motion_after_caret_completion() {
            let mut session = normal_session();
            let mut field = FakeField::from_marked_text("|one two three four");

            let first = session.handle_input_key(
                InputId(1),
                char_input('w'),
                supported_field_facts(),
            );
            for (id, key) in [(2, '2'), (3, 'w')] {
                let queued = session.handle_input_key(
                    InputId(id),
                    char_input(key),
                    supported_field_facts(),
                );

                assert_eq!(queued.decision, KeyHandlingDecision::Defer);
                assert!(queued.update.requests.is_empty());
            }

            let snapshot = first
                .update
                .requests
                .into_iter()
                .next()
                .expect("first w should request a snapshot");
            let mut completed =
                finish_word_motion(&mut session, &mut field, snapshot);
            assert_eq!(field.marked_text(), "one |two three four");

            let Some(snapshot @ PlatformRequest::ReadFieldSnapshot { .. }) =
                completed.requests.pop()
            else {
                panic!(
                    "after the first w, draining must continue past the queued 2 and request a snapshot for 2w"
                );
            };
            let mut released = Vec::new();
            for request in completed.requests {
                let PlatformRequest::DiscardInputs { input_ids, .. } = request
                else {
                    panic!(
                        "only retained-event cleanup should precede the 2w snapshot"
                    );
                };
                released.extend(input_ids);
            }
            assert_eq!(released, [InputId(2), InputId(3)]);

            let completed =
                finish_word_motion(&mut session, &mut field, snapshot);

            assert_eq!(
                field.marked_text(),
                "one two three |four",
                "2w should move from two to four"
            );
            assert!(completed.requests.is_empty());
        }

        #[test]
        fn refused_selection_change_discards_queued_input() {
            let mut session = normal_session();
            let mut field = FakeField::from_marked_text("|one two");
            let first = press_char(&mut session, 1, 'w');
            let snapshot = first.update.requests.into_iter().next().unwrap();
            let planned = field.fulfill(&mut session, snapshot);
            let [
                PlatformRequest::SetSelection {
                    session_id,
                    operation_id,
                    start,
                    length: 0,
                },
            ] = planned.requests.as_slice()
            else {
                panic!("expected one caret move");
            };
            let queued = press_char(&mut session, 2, 'w');
            assert_eq!(queued.decision, KeyHandlingDecision::Defer);

            let refused =
                session.handle_selection_change_reply(SelectionChangeReply {
                    session_id: *session_id,
                    operation_id: *operation_id,
                    outcome: SelectionChangeOutcome::RefusedBeforeChange,
                });

            assert_eq!(
                refused.failure,
                Some(FieldSessionFailure::SelectionChangeRefused)
            );
            assert_only_discard(&refused, InputId(2));
            assert!(session.queued_inputs.is_empty());
            assert_eq!(field.marked_text(), "|one two");

            let late =
                session.handle_selection_change_reply(SelectionChangeReply {
                    session_id: *session_id,
                    operation_id: *operation_id,
                    outcome: SelectionChangeOutcome::Finished {
                        readback: Ok(FieldSnapshot::new(
                            &field.text,
                            start.0,
                            0,
                        )
                        .unwrap()),
                    },
                });
            assert_unchanged_update(&late);
        }

        fn overflow_queue(
            session: &mut FieldSession,
            first_id: u64,
        ) -> (u64, KeyResponse) {
            let overflow_id = first_id + MAX_QUEUED_INPUTS as u64;
            for id in first_id..overflow_id {
                let queued = press_char(session, id, 'w');
                assert_eq!(
                    queued.decision,
                    KeyHandlingDecision::Defer,
                    "input {id} should still fit in the queue"
                );
            }

            (overflow_id, press_char(session, overflow_id, 'w'))
        }

        #[test]
        fn overflow_during_pending_delivery_preserves_the_full_queue() {
            let mut session = normal_session();
            let mut field = FakeField::from_marked_text("|one two");
            let first = field.type_char(&mut session, 1, 'w');
            for (id, key) in [(2, 'i'), (3, 'x')] {
                assert_eq!(
                    field.type_char(&mut session, id, key).decision,
                    KeyHandlingDecision::Defer
                );
            }

            let [snapshot] = first
                .update
                .requests
                .try_into()
                .expect("one snapshot request");
            let completed =
                finish_word_motion(&mut session, &mut field, snapshot);
            let [discard, delivery] = completed
                .requests
                .try_into()
                .expect("discard then delivery");
            assert!(field.execute(&mut session, discard).is_none());

            let first_queued_id = 4;
            let (overflow_id, overflow) =
                overflow_queue(&mut session, first_queued_id);

            assert_eq!(overflow.decision, KeyHandlingDecision::Consume);
            assert_eq!(
                overflow.update.failure,
                Some(FieldSessionFailure::QueueOverflowFailure)
            );
            assert!(
                overflow.update.requests.is_empty(),
                "overflow issued {:?}",
                overflow.update.requests
            );

            let acknowledged = field.fulfill(&mut session, delivery);

            assert!(overflow.update.ui_state.notice.is_some());
            assert_eq!(
                acknowledged.ui_state.notice,
                overflow.update.ui_state.notice
            );
            assert_eq!(field.marked_text(), "one x|two");
            let [PlatformRequest::DeliverInputs { input_ids, .. }] =
                acknowledged.requests.as_slice()
            else {
                panic!(
                    "expected one delivery for the full queue, got {:?}",
                    acknowledged.requests
                );
            };
            let expected_ids: Vec<_> =
                (first_queued_id..overflow_id).map(InputId).collect();
            assert_eq!(input_ids, &expected_ids);

            let fresh = field.type_char(&mut session, overflow_id + 1, 'z');

            assert_eq!(fresh.decision, KeyHandlingDecision::Defer);
            assert_eq!(fresh.update.ui_state.notice, None);
            assert_eq!(fresh.update.failure, None);
            assert!(fresh.update.requests.is_empty());
        }

        #[test]
        fn older_queued_keys_cannot_clear_or_replace_an_overflow_notice() {
            for key in ['w', 'G'] {
                let mut session = normal_session();
                let mut field = FakeField::from_marked_text("|one two");
                let delivery =
                    pending_delivery(&mut field, &mut session, 'w', 'x');

                // Escape will take us back to Normal when delivery finishes.
                let escape = session.handle_input_key(
                    InputId(4),
                    KeyInput {
                        key: Key::Escape,
                        modifiers: Modifiers::default(),
                    },
                    supported_field_facts(),
                );
                assert_eq!(escape.decision, KeyHandlingDecision::Defer);

                let overflow_id = 4 + MAX_QUEUED_INPUTS as u64;
                for id in 5..overflow_id {
                    let queued = field.type_char(&mut session, id, key);
                    assert_eq!(queued.decision, KeyHandlingDecision::Defer);
                }
                let overflow = field.type_char(&mut session, overflow_id, 'z');
                let notice = overflow.update.ui_state.notice;
                assert!(matches!(notice, Some(UserFacingNotice::Error(_))));

                let delivered = field.fulfill(&mut session, delivery);
                let [_, snapshot] = delivered.requests.try_into().unwrap();
                let planned = field.fulfill(&mut session, snapshot);
                let [caret] = planned.requests.try_into().unwrap();
                let entered = field.fulfill(&mut session, caret);

                assert_eq!(entered.ui_state.mode, Mode::Normal);
                assert_eq!(entered.ui_state.notice, notice, "queued {key}");

                let fresh = press_char(&mut session, overflow_id + 1, 'f');
                assert_eq!(fresh.update.ui_state.notice, None);
            }
        }

        #[test]
        fn queue_overflow_discards_retained_inputs() {
            let mut session = normal_session();
            let first = press_char(&mut session, 1, 'w');
            assert!(matches!(
                first.update.requests.as_slice(),
                [PlatformRequest::ReadFieldSnapshot { .. }]
            ));

            let (overflow_id, overflow) = overflow_queue(&mut session, 2);

            assert_eq!(overflow.decision, KeyHandlingDecision::Consume);
            assert_eq!(
                overflow.update.failure,
                Some(FieldSessionFailure::QueueOverflowFailure)
            );
            let [PlatformRequest::DiscardInputs { input_ids, .. }] =
                overflow.update.requests.as_slice()
            else {
                panic!("expected one discard request on overflow");
            };
            let expected_ids: Vec<_> = (2..overflow_id).map(InputId).collect();
            assert_eq!(
                input_ids, &expected_ids,
                "release every retained ID in order"
            );
            assert!(session.queued_inputs.is_empty());
        }

        #[test]
        fn failed_entry_snapshot_resumes_input_after_queue_overflow() {
            let (mut session, mut registers) =
                independent_session_with_registers();
            let escape = KeyInput {
                key: Key::Escape,
                modifiers: Modifiers::default(),
            };
            let entry = session.handle_input_key(
                InputId(1),
                escape,
                supported_field_facts(),
            );
            let [
                PlatformRequest::ReadFieldSnapshot {
                    session_id,
                    operation_id,
                },
            ] = entry.update.requests.as_slice()
            else {
                panic!("expected a normal-entry snapshot");
            };

            let (overflow_id, overflow) = overflow_queue(&mut session, 2);

            assert_eq!(
                overflow.update.failure,
                Some(FieldSessionFailure::QueueOverflowFailure)
            );

            let reply = FieldSnapshotReply {
                session_id: *session_id,
                operation_id: *operation_id,
                result: Err(FieldSnapshotFailure::AcquisitionFailed),
            };
            let failed = session.handle_snapshot_reply(reply, &mut registers);

            assert_eq!(
                failed.failure,
                Some(FieldSessionFailure::SnapshotAcquisitionFailed)
            );
            assert_eq!(failed.ui_state.mode, Mode::Insert);
            assert!(failed.requests.is_empty());

            let typed = press_char(&mut session, overflow_id + 1, 'a');

            assert_eq!(typed.decision, KeyHandlingDecision::PassThrough);
            assert_eq!(typed.update.failure, None);

            let retry = session.handle_input_key(
                InputId(overflow_id + 2),
                escape,
                supported_field_facts(),
            );

            assert_eq!(retry.decision, KeyHandlingDecision::Consume);
            assert!(matches!(
                retry.update.requests.as_slice(),
                [PlatformRequest::ReadFieldSnapshot {
                    session_id: id,
                    operation_id: next,
                }] if id == session_id && next != operation_id
            ));
        }

        fn assert_input_suspended(session: &mut FieldSession, id: u64) {
            let blocked = press_char(session, id, 'w');

            assert_eq!(blocked.decision, KeyHandlingDecision::Consume);
            assert_eq!(
                blocked.update.failure,
                Some(FieldSessionFailure::QueueOverflowFailure)
            );
            assert_eq!(
                blocked.update.ui_state.notice,
                Some(UserFacingNotice::Error(
                    UserFacingError::InputQueueOverflow { limit: 64 }
                ))
            );
            assert!(blocked.update.requests.is_empty());
            assert!(session.queued_inputs.is_empty());
        }

        fn assert_fresh_word_motion_starts(
            session: &mut FieldSession,
            id: u64,
        ) {
            let fresh = press_char(session, id, 'w');

            assert_eq!(fresh.decision, KeyHandlingDecision::Consume);
            assert_eq!(fresh.update.failure, None);
            assert_eq!(fresh.update.ui_state.notice, None);
            assert!(matches!(
                fresh.update.requests.as_slice(),
                [PlatformRequest::ReadFieldSnapshot { .. }]
            ));
        }

        #[test]
        fn overflow_during_word_snapshot_suspends_input_until_caret_reply() {
            let mut session = normal_session();
            let mut field = FakeField::from_marked_text("|one two three");
            let motion = press_char(&mut session, 1, 'w');
            let [snapshot] =
                motion.update.requests.try_into().expect("one snapshot");

            assert!(matches!(
                snapshot,
                PlatformRequest::ReadFieldSnapshot { .. }
            ));

            let (overflow_id, overflow) = overflow_queue(&mut session, 2);

            assert_eq!(
                overflow.update.failure,
                Some(FieldSessionFailure::QueueOverflowFailure)
            );
            let notice = overflow.update.ui_state.notice;
            assert!(notice.is_some());
            assert_input_suspended(&mut session, overflow_id + 1);

            let planned = field.fulfill(&mut session, snapshot);

            assert_eq!(planned.failure, None);
            assert_eq!(planned.ui_state.notice, notice);
            let [caret] = planned
                .requests
                .try_into()
                .expect("the original w should request one caret move");
            assert!(matches!(caret, PlatformRequest::SetSelection { .. }));
            assert_input_suspended(&mut session, overflow_id + 2);

            let completed = field.fulfill(&mut session, caret);

            assert_eq!(field.marked_text(), "one |two three");
            assert_unchanged_update(&completed);
            assert_eq!(completed.ui_state.notice, notice);
            assert_fresh_word_motion_starts(&mut session, overflow_id + 3);
        }

        #[test]
        fn overflow_during_find_resumes_input_when_snapshot_has_no_match() {
            let mut session = normal_session();
            let mut field = FakeField::from_marked_text("|one two");
            press_char(&mut session, 1, 'f');
            let motion = press_char(&mut session, 2, 'z');
            let [snapshot] =
                motion.update.requests.try_into().expect("one snapshot");

            assert!(matches!(
                snapshot,
                PlatformRequest::ReadFieldSnapshot { .. }
            ));

            let (overflow_id, overflow) = overflow_queue(&mut session, 3);

            assert_eq!(
                overflow.update.failure,
                Some(FieldSessionFailure::QueueOverflowFailure)
            );
            assert_input_suspended(&mut session, overflow_id + 1);

            let completed = field.fulfill(&mut session, snapshot);

            assert_eq!(field.marked_text(), "|one two");
            assert_unchanged_update(&completed);
            assert_fresh_word_motion_starts(&mut session, overflow_id + 2);
        }

        #[test]
        fn refused_selection_change_after_overflow_retires_session() {
            let mut session = normal_session();
            let mut field = FakeField::from_marked_text("|one two");
            let first = press_char(&mut session, 1, 'w');
            let snapshot = first
                .update
                .requests
                .into_iter()
                .next()
                .expect("w should request a snapshot");
            let planned = field.fulfill(&mut session, snapshot);
            let [
                PlatformRequest::SetSelection {
                    session_id,
                    operation_id,
                    ..
                },
            ] = planned.requests.as_slice()
            else {
                panic!("expected a pending caret move");
            };

            let (overflow_id, overflow) = overflow_queue(&mut session, 2);
            assert_eq!(
                overflow.update.failure,
                Some(FieldSessionFailure::QueueOverflowFailure)
            );

            let refused =
                session.handle_selection_change_reply(SelectionChangeReply {
                    session_id: *session_id,
                    operation_id: *operation_id,
                    outcome: SelectionChangeOutcome::RefusedBeforeChange,
                });

            assert_eq!(
                refused.failure,
                Some(FieldSessionFailure::SelectionChangeRefused)
            );
            assert!(refused.requests.is_empty());
            assert!(
                session.is_retired(),
                "refusal after overflow should retire the session"
            );

            let fresh = press_char(&mut session, overflow_id + 1, 'w');
            assert_eq!(fresh.decision, KeyHandlingDecision::PassThrough);
            assert_eq!(fresh.update.failure, None);
            assert!(fresh.update.requests.is_empty());
        }

        #[test]
        fn queue_overflow_preserves_an_already_dispatched_caret_move() {
            let mut session = normal_session();
            let mut field = FakeField::from_marked_text("|one two three");
            let first = press_char(&mut session, 1, 'w');
            let snapshot = first
                .update
                .requests
                .into_iter()
                .next()
                .expect("the first w should request a snapshot");
            let planned = field.fulfill(&mut session, snapshot);
            let Ok(
                [
                    caret_move @ PlatformRequest::SetSelection {
                        operation_id,
                        ..
                    },
                ],
            ) = <[PlatformRequest; 1]>::try_from(planned.requests)
            else {
                panic!("the snapshot should produce one caret move");
            };

            // The adapter has the move, but hasn't reported its completion.
            let (overflow_id, overflow) = overflow_queue(&mut session, 2);

            assert_eq!(
                overflow.update.failure,
                Some(FieldSessionFailure::QueueOverflowFailure)
            );
            assert!(
                matches!(
                    session.execution.pending_request(),
                    Some(PendingFieldRequest::SelectionChange {
                        operation_id: pending,
                        ..
                    }) if *pending == operation_id
                ),
                "overflow must preserve the dispatched move"
            );
            assert_eq!(field.marked_text(), "|one two three");

            let completion = field.fulfill(&mut session, caret_move);

            assert_eq!(
                field.marked_text(),
                "one |two three",
                "the original w should finish at two"
            );
            assert_ne!(session.execution.operation_id(), Some(operation_id));
            assert!(
                !completion.requests.iter().any(|request| matches!(
                    request,
                    PlatformRequest::SetSelection { .. }
                )),
                "completion must not dispatch a second caret move"
            );

            let fresh = press_char(&mut session, overflow_id + 1, 'w');

            assert_eq!(fresh.decision, KeyHandlingDecision::Consume);
            assert_eq!(
                fresh.update.failure, None,
                "verified caret completion should resume command acceptance"
            );
            assert!(
                matches!(
                    fresh.update.requests.as_slice(),
                    [PlatformRequest::ReadFieldSnapshot { .. }]
                ),
                "the fresh w should start its own motion"
            );
        }

        #[test]
        fn target_loss_discards_queued_input_on_retirement() {
            let mut session = normal_session();
            let mut registers = Registers::new(session.config.clone());
            let first = press_char(&mut session, 1, 'w');
            let [
                PlatformRequest::ReadFieldSnapshot {
                    session_id,
                    operation_id,
                },
            ] = first.update.requests.as_slice()
            else {
                panic!("expected one snapshot request");
            };
            let queued = press_char(&mut session, 2, 'w');
            assert_eq!(queued.decision, KeyHandlingDecision::Defer);

            let reply = FieldSnapshotReply {
                session_id: *session_id,
                operation_id: *operation_id,
                result: Err(FieldSnapshotFailure::TargetUnavailable),
            };
            let retired = session.handle_snapshot_reply(reply, &mut registers);

            assert_eq!(
                retired.failure,
                Some(FieldSessionFailure::FieldTargetUnavailable)
            );
            assert!(session.is_retired());
            assert_only_discard(&retired, InputId(2));
            assert!(session.queued_inputs.is_empty());

            let text: Vec<u16> = "one two".encode_utf16().collect();
            let reply = FieldSnapshotReply {
                session_id: *session_id,
                operation_id: *operation_id,
                result: Ok(FieldSnapshot::new(&text, 0, 0).unwrap()),
            };
            let late = session.handle_snapshot_reply(reply, &mut registers);
            assert!(late.requests.is_empty());
            assert_eq!(late.failure, None);
            assert_eq!(
                press_char(&mut session, 3, 'y').decision,
                KeyHandlingDecision::PassThrough
            );
        }

        // The host applied x, but the adapter cannot confirm that yet.
        // Keep its event until confirmation or retirement.
        fn report_unresolved_x(
            session: &mut FieldSession,
            field: &mut FakeField,
        ) -> InputDeliveryReply {
            let first = field.type_char(session, 1, 'w');
            for (id, key) in [(2, 'i'), (3, 'x')] {
                assert_eq!(
                    field.type_char(session, id, key).decision,
                    KeyHandlingDecision::Defer
                );
            }
            let [snapshot] = first
                .update
                .requests
                .try_into()
                .expect("one snapshot request");
            let completed = finish_word_motion(session, field, snapshot);
            let [discard, delivery] = completed
                .requests
                .try_into()
                .expect("discard then delivery");
            assert!(field.execute(session, discard).is_none());

            let PlatformRequest::DeliverInputs {
                session_id,
                operation_id,
                input_ids,
            } = delivery
            else {
                panic!("expected delivery of x");
            };
            assert_eq!(input_ids.as_slice(), [InputId(3)]);
            assert_eq!(field.retained, [(InputId(3), 'x')]);
            field.insert_char(field.retained[0].1);

            let unresolved =
                session.handle_input_delivery_reply(InputDeliveryReply {
                    session_id,
                    operation_id,
                    outcome: InputDeliveryOutcome::Unresolved,
                });
            assert!(unresolved.requests.is_empty());
            assert_eq!(unresolved.failure, None);

            InputDeliveryReply {
                session_id,
                operation_id,
                outcome: InputDeliveryOutcome::Delivered,
            }
        }

        #[test]
        fn unresolved_input_delivery_waits_for_confirmation_before_delivering_y()
         {
            let mut session = normal_session();
            let mut field = FakeField::from_marked_text("|one two");
            let confirmation = report_unresolved_x(&mut session, &mut field);

            let later = field.type_char(&mut session, 4, 'y');
            assert_eq!(later.decision, KeyHandlingDecision::Defer);
            assert!(later.update.requests.is_empty());
            assert_eq!(field.marked_text(), "one x|two");

            field.take_retained(InputId(3));
            let confirmed = session.handle_input_delivery_reply(confirmation);
            let [delivery] =
                confirmed.requests.try_into().expect("one delivery for y");
            let finished = field.fulfill(&mut session, delivery);

            assert!(finished.requests.is_empty());
            assert_eq!(finished.failure, None);
            assert_eq!(field.marked_text(), "one xy|two");
            assert!(field.retained.is_empty());
        }

        #[test]
        fn focus_change_before_delivery_discards_old_field_input() {
            // Both sessions retain input 3. Leave the delivery requests
            // unexecuted so the two adapter-owned events coexist.
            let mut session_a = normal_session();
            let mut field_a = FakeField::from_marked_text("|one two");
            let delivery_a =
                pending_delivery(&mut field_a, &mut session_a, 'w', 'x');
            let y = field_a.type_char(&mut session_a, 4, 'y');
            assert_eq!(y.decision, KeyHandlingDecision::Defer);

            let retired = session_a.retire();
            let mut session_b = independent_session(2);
            session_b.mode = Mode::Normal;
            let mut field_b = FakeField::from_marked_text("other|");
            let delivery_b =
                pending_delivery(&mut field_b, &mut session_b, 'b', 'z');

            // A's outstanding work reaches the adapter after focus moved to B.
            assert_only_discard(&retired, InputId(4));
            let [discard_y] =
                retired.requests.try_into().expect("discard queued y");
            assert!(field_a.execute(&mut session_a, discard_y).is_none());
            if let Some(update) = field_a.execute(&mut session_a, delivery_a) {
                assert!(update.requests.is_empty());
            }

            assert_eq!(field_a.marked_text(), "one |two");
            assert!(field_a.retained.is_empty());
            assert_eq!(field_b.marked_text(), "|other");
            assert_eq!(field_b.retained, [(InputId(3), 'z')]);

            let completed = field_b.fulfill(&mut session_b, delivery_b);
            assert!(completed.requests.is_empty());
            assert!(field_b.retained.is_empty());
            assert_eq!(field_b.marked_text(), "z|other");
        }

        #[test]
        fn retiring_unresolved_input_delivery_discards_y_and_ignores_late_confirmation()
         {
            let mut session = normal_session();
            let mut field = FakeField::from_marked_text("|one two");
            let late_confirmation =
                report_unresolved_x(&mut session, &mut field);
            let later = field.type_char(&mut session, 4, 'y');
            assert_eq!(later.decision, KeyHandlingDecision::Defer);

            let retired = session.retire();
            field.take_retained(InputId(3));
            assert_only_discard(&retired, InputId(4));
            let [discard] =
                retired.requests.try_into().expect("one discard for y");
            assert!(field.execute(&mut session, discard).is_none());
            assert!(field.retained.is_empty());

            let ignored =
                session.handle_input_delivery_reply(late_confirmation);
            assert!(ignored.requests.is_empty());
            assert_eq!(ignored.failure, None);
            assert_eq!(field.marked_text(), "one x|two");

            let fresh = field.type_char(&mut session, 5, 'z');
            assert_eq!(fresh.decision, KeyHandlingDecision::PassThrough);
            assert_eq!(field.marked_text(), "one xz|two");
        }

        #[test]
        fn refused_delivery_discards_later_typing() {
            let mut session = normal_session();
            let mut field = FakeField::from_marked_text("|one two");

            // enter wix
            let first = field.type_char(&mut session, 1, 'w');
            for (id, key) in [(2, 'i'), (3, 'x')] {
                assert_eq!(
                    field.type_char(&mut session, id, key).decision,
                    KeyHandlingDecision::Defer
                );
            }

            let [snapshot] = first
                .update
                .requests
                .try_into()
                .expect("one snapshot request");

            let completed =
                finish_word_motion(&mut session, &mut field, snapshot);

            let [discard, delivery] = completed
                .requests
                .try_into()
                .expect("discard then delivery");

            assert!(field.execute(&mut session, discard).is_none());
            assert!(matches!(
                &delivery,
                PlatformRequest::DeliverInputs { input_ids, .. }
                    if input_ids.as_slice() == [InputId(3)]
            ));

            let later = field.type_char(&mut session, 4, 'y');

            assert_eq!(later.decision, KeyHandlingDecision::Defer);
            assert!(later.update.requests.is_empty());
            assert_eq!(field.marked_text(), "one |two");
            assert_eq!(field.retained, [(InputId(3), 'x'), (InputId(4), 'y')]);

            let refused = field.refuse_delivery(&mut session, delivery);

            assert_eq!(field.retained, [(InputId(4), 'y')]);
            assert_only_discard(&refused, InputId(4));

            let [discard] =
                refused.requests.try_into().expect("one discard request");
            assert!(field.execute(&mut session, discard).is_none());

            assert!(field.retained.is_empty());
            assert_eq!(field.marked_text(), "one |two");

            let next = field.type_char(&mut session, 5, 'z');
            assert_eq!(next.decision, KeyHandlingDecision::PassThrough);
            assert_eq!(field.marked_text(), "one z|two");
        }

        #[test]
        fn partial_delivery_keeps_the_delivered_prefix_and_discards_later_typing()
         {
            let mut session = normal_session();
            let mut field = FakeField::from_marked_text("|one two");
            let first = field.type_char(&mut session, 1, 'w');
            for (id, key) in [(2, 'i'), (3, 'x'), (4, 'y')] {
                assert_eq!(
                    field.type_char(&mut session, id, key).decision,
                    KeyHandlingDecision::Defer
                );
            }

            let [snapshot] = first
                .update
                .requests
                .try_into()
                .expect("one snapshot request");
            let completed =
                finish_word_motion(&mut session, &mut field, snapshot);
            let [discard, delivery] = completed
                .requests
                .try_into()
                .expect("discard then delivery");
            assert!(field.execute(&mut session, discard).is_none());

            let PlatformRequest::DeliverInputs {
                session_id,
                operation_id,
                input_ids,
            } = delivery
            else {
                panic!("expected a delivery request, got {delivery:?}");
            };
            let [x, y] = input_ids.try_into().expect("two inputs in the batch");
            assert_eq!([x, y], [InputId(3), InputId(4)]);
            let later = field.type_char(&mut session, 5, 'z');
            assert_eq!(later.decision, KeyHandlingDecision::Defer);
            assert!(later.update.requests.is_empty());

            // The adapter inserted x and knows it never sent y.
            let key = field.take_retained(x);
            field.insert_char(key);
            field.take_retained(y);
            let partial =
                session.handle_input_delivery_reply(InputDeliveryReply {
                    session_id,
                    operation_id,
                    outcome: InputDeliveryOutcome::Partial,
                });

            assert_eq!(field.marked_text(), "one x|two");
            assert_eq!(field.retained, [(InputId(5), 'z')]);
            assert_only_discard(&partial, InputId(5));

            let [discard] =
                partial.requests.try_into().expect("one discard request");
            assert!(field.execute(&mut session, discard).is_none());
            assert!(field.retained.is_empty());
            assert_eq!(field.marked_text(), "one x|two");

            let next = field.type_char(&mut session, 6, 'a');
            assert_eq!(next.decision, KeyHandlingDecision::PassThrough);
            assert_eq!(field.marked_text(), "one xa|two");
        }

        #[test]
        fn rapid_3feix_delivers_retained_x_after_the_verified_find() {
            let mut field = FakeField::from_marked_text("|e e e e");
            let mut session = normal_session();

            for (id, key) in [(1, '3'), (2, 'f')] {
                let prefix = field.type_char(&mut session, id, key);
                assert_eq!(prefix.decision, KeyHandlingDecision::Consume);
                assert!(prefix.update.requests.is_empty());
            }
            let find = field.type_char(&mut session, 3, 'e');
            assert_eq!(find.decision, KeyHandlingDecision::Consume);
            let [snapshot] =
                find.update.requests.try_into().expect("one find request");

            for (id, key) in [(4, 'i'), (5, 'x')] {
                let deferred = field.type_char(&mut session, id, key);
                assert_eq!(deferred.decision, KeyHandlingDecision::Defer);
                assert!(deferred.update.requests.is_empty());
            }
            assert_eq!(field.retained, [(InputId(4), 'i'), (InputId(5), 'x')]);

            let planned = field.fulfill(&mut session, snapshot);
            let [move_caret] =
                planned.requests.try_into().expect("one caret move");
            let verified = field.fulfill(&mut session, move_caret);

            assert_eq!(field.marked_text(), "e e e |e");
            assert_eq!(verified.failure, None);
            assert_eq!(verified.ui_state.mode, Mode::Insert);
            let [discard, deliver] =
                verified.requests.try_into().expect("discard then deliver");
            assert!(field.execute(&mut session, discard).is_none());
            assert_eq!(field.retained, [(InputId(5), 'x')]);
            assert_eq!(field.marked_text(), "e e e |e");

            let acknowledged = field.fulfill(&mut session, deliver);

            assert_eq!(field.marked_text(), "e e e x|e");
            assert!(field.retained.is_empty());
            assert_eq!(acknowledged.failure, None);
            assert!(acknowledged.requests.is_empty());
            assert!(matches!(session.execution, FieldExecutionState::Idle));
        }

        #[test]
        fn finishing_word_motion_requests_delivery_of_queued_insert_input() {
            let mut session = normal_session();
            let mut field = FakeField::from_marked_text("|one two");

            let w_press = press_char(&mut session, 1, 'w');
            let insert_press = press_char(&mut session, 2, 'i');
            let x_char_press = press_char(&mut session, 3, 'x');
            let y_char_press = press_char(&mut session, 4, 'y');

            assert_eq!(w_press.decision, KeyHandlingDecision::Consume);
            assert_eq!(insert_press.decision, KeyHandlingDecision::Defer);
            assert_eq!(x_char_press.decision, KeyHandlingDecision::Defer);
            assert_eq!(y_char_press.decision, KeyHandlingDecision::Defer);

            let w_completed = finish_word_motion(
                &mut session,
                &mut field,
                w_press.update.requests.into_iter().next().unwrap(),
            );

            assert_eq!(field.marked_text(), "one |two");

            let requests = w_completed.requests.as_slice();
            let [
                PlatformRequest::DiscardInputs {
                    input_ids: discarded_ids,
                    ..
                },
                PlatformRequest::DeliverInputs {
                    input_ids: delivered_ids,
                    operation_id: deliver_operation_id,
                    ..
                },
            ] = requests
            else {
                panic!(
                    "expected a discard followed by a delivery, got {requests:#?}"
                );
            };

            assert_eq!(discarded_ids.as_slice(), [InputId(2)]);
            assert_eq!(delivered_ids.as_slice(), [InputId(3), InputId(4)]);

            let Some(PendingFieldRequest::InputDelivery {
                operation_id: actual_operation_id,
            }) = session.execution.pending_request()
            else {
                panic!("expected a pending input delivery");
            };

            assert_eq!(actual_operation_id, deliver_operation_id);
        }

        #[test]
        fn queued_escape_after_insert_requests_normal_entry_snapshot() {
            let mut session = normal_session();
            let mut field = FakeField::from_marked_text("|one two");
            let escape = KeyInput {
                key: Key::Escape,
                modifiers: Modifiers::default(),
            };

            let first = press_char(&mut session, 1, 'w');
            let insert = press_char(&mut session, 2, 'i');
            let escape = session.handle_input_key(
                InputId(3),
                escape,
                supported_field_facts(),
            );

            assert_eq!(insert.decision, KeyHandlingDecision::Defer);
            assert_eq!(escape.decision, KeyHandlingDecision::Defer);

            let snapshot = first.update.requests.into_iter().next().unwrap();
            let completed =
                finish_word_motion(&mut session, &mut field, snapshot);

            let requests = completed.requests.as_slice();
            let [
                discards @ ..,
                PlatformRequest::ReadFieldSnapshot { operation_id, .. },
            ] = requests
            else {
                panic!("expected a normal-entry snapshot, got {requests:#?}");
            };
            let mut discarded_ids = Vec::new();
            for request in discards {
                let PlatformRequest::DiscardInputs { input_ids, .. } = request
                else {
                    panic!("expected retained input discard, got {request:?}");
                };
                discarded_ids.extend_from_slice(input_ids);
            }

            assert_eq!(discarded_ids, [InputId(2), InputId(3)]);
            assert!(session.queued_inputs.is_empty());
            assert_eq!(completed.ui_state.mode, Mode::Insert);
            assert!(matches!(
                session.execution.pending_request(),
                Some(PendingFieldRequest::Snapshot {
                    operation_id: pending_id,
                    purpose: FieldOperationPurpose::EnterNormalMode,
                }) if pending_id == operation_id
            ));
        }

        fn awaiting_entry_snapshot_with_queued_x()
        -> (FieldSession, FieldSessionId, OperationId) {
            let mut session = normal_session();
            let mut field = FakeField::from_marked_text("|one two");

            // Queue i, Escape, x while the word motion is still pending.
            let motion = press_char(&mut session, 1, 'w');
            press_char(&mut session, 2, 'i');
            session.handle_input_key(
                InputId(3),
                KeyInput {
                    key: Key::Escape,
                    modifiers: Modifiers::default(),
                },
                supported_field_facts(),
            );
            let queued = press_char(&mut session, 4, 'x');
            assert_eq!(queued.decision, KeyHandlingDecision::Defer);

            let [snapshot] = motion.update.requests.try_into().unwrap();
            let entry = finish_word_motion(&mut session, &mut field, snapshot);
            let Some(PlatformRequest::ReadFieldSnapshot {
                session_id,
                operation_id,
            }) = entry.requests.last()
            else {
                panic!("expected a normal-entry snapshot");
            };

            (session, *session_id, *operation_id)
        }

        #[test]
        fn invalid_normal_entry_discards_input_queued_after_escape() {
            let (mut session, session_id, operation_id) =
                awaiting_entry_snapshot_with_queued_x();
            let mut registers = Registers::new(session.config.clone());

            // The host reports a caret inside a grapheme cluster.
            let text: Vec<u16> = "e\u{301}".encode_utf16().collect();
            let reply = FieldSnapshotReply {
                session_id,
                operation_id,
                result: Ok(FieldSnapshot::new(&text, 1, 0).unwrap()),
            };
            let update = session.handle_snapshot_reply(reply, &mut registers);

            assert_eq!(
                update.failure,
                Some(FieldSessionFailure::InvalidPlanningContext)
            );
            assert!(session.is_retired());
            assert_only_discard(&update, InputId(4));
        }

        #[test]
        fn failed_entry_snapshot_discards_queued_input_and_allows_retry() {
            let (mut session, session_id, operation_id) =
                awaiting_entry_snapshot_with_queued_x();
            let mut registers = Registers::new(session.config.clone());

            let reply = FieldSnapshotReply {
                session_id,
                operation_id,
                result: Err(FieldSnapshotFailure::AcquisitionFailed),
            };
            let update = session.handle_snapshot_reply(reply, &mut registers);

            assert_eq!(
                update.failure,
                Some(FieldSessionFailure::SnapshotAcquisitionFailed)
            );
            assert_eq!(update.ui_state.mode, Mode::Insert);
            assert!(!session.is_retired());
            assert_only_discard(&update, InputId(4));

            let retry = session.handle_input_key(
                InputId(5),
                KeyInput {
                    key: Key::Escape,
                    modifiers: Modifiers::default(),
                },
                supported_field_facts(),
            );

            assert_eq!(retry.decision, KeyHandlingDecision::Consume);
            assert!(matches!(
                retry.update.requests.as_slice(),
                [PlatformRequest::ReadFieldSnapshot {
                    session_id: id,
                    operation_id: next,
                }] if *id == session_id && *next != operation_id
            ));
        }

        #[test]
        fn later_typing_waits_for_pending_insert_delivery() {
            use crate::field_session::protocol::{
                InputDeliveryOutcome, InputDeliveryReply,
            };

            let mut session = normal_session();
            let mut field = FakeField::from_marked_text("|one two");
            let first = press_char(&mut session, 1, 'w');
            for (id, key) in [(2, 'i'), (3, 'x')] {
                assert_eq!(
                    press_char(&mut session, id, key).decision,
                    KeyHandlingDecision::Defer
                );
            }

            let snapshot = first.update.requests.into_iter().next().unwrap();
            let completed =
                finish_word_motion(&mut session, &mut field, snapshot);

            assert_eq!(completed.ui_state.mode, Mode::Insert);
            let requests = completed.requests.as_slice();
            let [
                PlatformRequest::DiscardInputs { .. },
                PlatformRequest::DeliverInputs {
                    session_id: x_session,
                    operation_id: x_op,
                    input_ids,
                },
            ] = requests
            else {
                panic!("expected discard then delivery, got {requests:#?}");
            };
            assert_eq!(input_ids.as_slice(), [InputId(3)]);
            assert!(session.queued_inputs.is_empty());

            let later = press_char(&mut session, 4, 'y');

            assert_eq!(
                later.decision,
                KeyHandlingDecision::Defer,
                "y must wait for delivery of x"
            );
            assert!(later.update.requests.is_empty());
            let queued: Vec<_> = session
                .queued_inputs
                .iter()
                .map(|queued_input| queued_input.id)
                .collect();
            assert_eq!(queued, [InputId(4)]);

            let acknowledged =
                session.handle_input_delivery_reply(InputDeliveryReply {
                    session_id: *x_session,
                    operation_id: *x_op,
                    outcome: InputDeliveryOutcome::Delivered,
                });

            let requests = acknowledged.requests.as_slice();
            let &[
                PlatformRequest::DeliverInputs {
                    session_id: y_session,
                    operation_id: y_op,
                    ref input_ids,
                },
            ] = requests
            else {
                panic!(
                    "expected delivery of y after x was delivered, got {requests:#?}"
                );
            };
            assert_eq!(input_ids.as_slice(), [InputId(4)]);
            assert_eq!(y_session, *x_session);
            assert_ne!(y_op, *x_op);
        }

        #[test]
        fn wrong_session_delivery_reply_leaves_later_typing_queued() {
            let mut session = normal_session();
            let mut field = FakeField::from_marked_text("|one two");
            let first = press_char(&mut session, 1, 'w');
            press_char(&mut session, 2, 'i');
            press_char(&mut session, 3, 'x');

            let [snapshot] = first
                .update
                .requests
                .try_into()
                .expect("one snapshot request");
            let completed =
                finish_word_motion(&mut session, &mut field, snapshot);
            let [
                PlatformRequest::DiscardInputs { .. },
                PlatformRequest::DeliverInputs {
                    session_id,
                    operation_id,
                    input_ids,
                },
            ] = completed.requests.as_slice()
            else {
                panic!("expected delivery of x");
            };
            assert_eq!(input_ids.as_slice(), [InputId(3)]);
            let y = press_char(&mut session, 4, 'y');
            assert_eq!(y.decision, KeyHandlingDecision::Defer);

            let delivered = |session_id| InputDeliveryReply {
                session_id,
                operation_id: *operation_id,
                outcome: InputDeliveryOutcome::Delivered,
            };
            let other_session = FieldSessionId(2);
            assert_ne!(*session_id, other_session);
            let ignored =
                session.handle_input_delivery_reply(delivered(other_session));

            assert!(ignored.requests.is_empty());
            assert_eq!(ignored.failure, None);

            let accepted =
                session.handle_input_delivery_reply(delivered(*session_id));

            let [PlatformRequest::DeliverInputs { input_ids, .. }] =
                accepted.requests.as_slice()
            else {
                panic!("expected delivery of y after the matching reply");
            };
            assert_eq!(input_ids.as_slice(), [InputId(4)]);
        }

        #[test]
        fn duplicate_delivery_reply_leaves_later_typing_queued() {
            let mut session = normal_session();
            let mut field = FakeField::from_marked_text("|one two");
            let first = press_char(&mut session, 1, 'w');
            press_char(&mut session, 2, 'i');
            press_char(&mut session, 3, 'x');

            let snapshot = first.update.requests.into_iter().next().unwrap();
            let completed =
                finish_word_motion(&mut session, &mut field, snapshot);
            let [
                PlatformRequest::DiscardInputs { .. },
                PlatformRequest::DeliverInputs {
                    session_id,
                    operation_id: x_op,
                    ..
                },
            ] = completed.requests.as_slice()
            else {
                panic!("expected delivery of x");
            };
            let delivered = |operation_id| InputDeliveryReply {
                session_id: *session_id,
                operation_id,
                outcome: InputDeliveryOutcome::Delivered,
            };

            press_char(&mut session, 4, 'y');
            let after_x = session.handle_input_delivery_reply(delivered(*x_op));
            let [
                PlatformRequest::DeliverInputs {
                    operation_id: y_op,
                    input_ids,
                    ..
                },
            ] = after_x.requests.as_slice()
            else {
                panic!("expected delivery of y");
            };
            assert_eq!(input_ids.as_slice(), [InputId(4)]);

            let z = press_char(&mut session, 5, 'z');
            assert_eq!(z.decision, KeyHandlingDecision::Defer);

            let duplicate =
                session.handle_input_delivery_reply(delivered(*x_op));

            assert!(duplicate.requests.is_empty());
            assert_eq!(duplicate.failure, None);
            assert_eq!(session.execution.operation_id(), Some(*y_op));
            assert_eq!(
                session.queued_inputs.front().map(|key| key.id),
                Some(InputId(5))
            );

            let after_y = session.handle_input_delivery_reply(delivered(*y_op));

            let [PlatformRequest::DeliverInputs { input_ids, .. }] =
                after_y.requests.as_slice()
            else {
                panic!("expected delivery of z");
            };
            assert_eq!(input_ids.as_slice(), [InputId(5)]);
        }

        #[test]
        fn queued_escape_cancels_the_count_before_the_next_word_motion() {
            let mut session = normal_session();
            let mut field = FakeField::from_marked_text("|one two three four");
            let escape = KeyInput {
                key: Key::Escape,
                modifiers: Modifiers::default(),
            };

            let first = session.handle_input_key(
                InputId(1),
                char_input('w'),
                supported_field_facts(),
            );
            for (id, input) in
                [(2, char_input('2')), (3, escape), (4, char_input('w'))]
            {
                let queued = session.handle_input_key(
                    InputId(id),
                    input,
                    supported_field_facts(),
                );

                assert_eq!(queued.decision, KeyHandlingDecision::Defer);
                assert!(queued.update.ui_state.pending_input.is_empty());
                assert!(queued.update.requests.is_empty());
            }

            let snapshot = first
                .update
                .requests
                .into_iter()
                .next()
                .expect("first w should request a snapshot");
            let mut drained =
                finish_word_motion(&mut session, &mut field, snapshot);
            assert_eq!(field.marked_text(), "one |two three four");

            let Some(snapshot @ PlatformRequest::ReadFieldSnapshot { .. }) =
                drained.requests.pop()
            else {
                panic!("the w after Escape should request a snapshot");
            };
            let finished =
                finish_word_motion(&mut session, &mut field, snapshot);

            assert_eq!(
                field.marked_text(),
                "one two |three four",
                "Escape should cancel 2 before w runs"
            );
            assert!(finished.requests.is_empty());
        }

        #[test]
        fn delete_word_requests_a_snapshot_only_after_the_motion() {
            let mut session = normal_session();

            let prefix = press_char(&mut session, 1, 'd');

            assert_eq!(prefix.decision, KeyHandlingDecision::Consume);
            assert_eq!(prefix.update.ui_state.pending_input, "d");
            assert!(prefix.update.requests.is_empty());

            let motion = press_char(&mut session, 2, 'w');

            assert_eq!(motion.decision, KeyHandlingDecision::Consume);
            assert_eq!(motion.update.ui_state.mode, Mode::Normal);
            assert!(motion.update.ui_state.pending_input.is_empty());
            assert!(matches!(
                motion.update.requests.as_slice(),
                [PlatformRequest::ReadFieldSnapshot {
                    session_id: FieldSessionId(1),
                    ..
                }]
            ));
        }

        mod yank {
            use super::*;
            use RegisterStyle::{Characterwise, Linewise};

            fn check(
                keys: &str,
                before: &str,
                after: &str,
                saved: &str,
                style: RegisterStyle,
            ) {
                let mut session = normal_session();
                let mut field = FakeField::from_marked_text(before);
                let mut requests = Vec::new();

                for (id, key) in (1..).zip(keys.chars()) {
                    let response = field.type_char(&mut session, id, key);
                    assert_eq!(response.decision, KeyHandlingDecision::Consume);
                    requests.extend(response.update.requests);
                }

                let [snapshot @ PlatformRequest::ReadFieldSnapshot { .. }]: [_;
                    1] = requests.try_into().unwrap()
                else {
                    panic!("expected a snapshot for {keys}");
                };
                let mut update = field.fulfill(&mut session, snapshot);

                assert_eq!(update.failure, None, "{keys}");
                check_yank_highlight(
                    &mut session,
                    &mut field,
                    &mut update,
                    saved,
                );
                assert_unnamed_register(&field, saved, style);

                if before == after {
                    assert!(update.requests.is_empty(), "{keys}");
                } else {
                    let [
                        caret @ PlatformRequest::SetSelection {
                            length: 0, ..
                        },
                    ]: [_; 1] = update.requests.try_into().unwrap()
                    else {
                        panic!("expected a caret correction for {keys}");
                    };

                    let finished = field.fulfill(&mut session, caret);

                    assert_eq!(finished.failure, None, "{keys}");
                    assert!(finished.requests.is_empty(), "{keys}");
                }

                assert_eq!(field.marked_text(), after, "{keys}");
                assert_eq!(session.ui_state().mode, Mode::Normal, "{keys}");
                assert!(session.execution.pending_request().is_none());
            }

            #[test]
            fn characterwise_yanks_land_on_the_first_yanked_grapheme() {
                for (keys, before, after, saved) in [
                    ("yw", "|one two", "|one two", "one "),
                    ("yb", "one |two", "|one two", "one "),
                    ("yiw", "one t|wo three", "one |two three", "two"),
                    ("yl", "a|e\u{301}z", "a|e\u{301}z", "e\u{301}"),
                ] {
                    check(keys, before, after, saved, Characterwise);
                }
            }

            #[test]
            fn linewise_yanks_preserve_the_column_when_possible() {
                for (keys, before, after, saved) in [
                    ("yy", "o|ne two", "o|ne two", "one two"),
                    ("yj", "a|b\ncd", "a|b\ncd", "ab\ncd"),
                    ("yk", "hi\nabcd|e", "h|i\nabcde", "hi\nabcde"),
                    ("yk", "one\nt|wo", "o|ne\ntwo", "one\ntwo"),
                ] {
                    check(keys, before, after, saved, Linewise);
                }
            }

            #[test]
            fn counted_yanks_preserve_style_across_line_breaks() {
                let words = "|one two\nthree four\nfive";
                let lines = "  a|b\r\ncd\r\nef";

                check(
                    "4yw",
                    words,
                    words,
                    "one two\nthree four",
                    Characterwise,
                );
                check("2yy", lines, lines, "  ab\r\ncd", Linewise);
            }

            #[test]
            fn empty_yanks_save_an_empty_value_with_the_correct_style() {
                check("y0", "|one", "|one", "", Characterwise);
                check("yy", "one\n|\nthree", "one\n|\nthree", "", Linewise);
            }
        }

        mod put {
            use super::*;

            fn plan(
                before: &str,
                keys: &str,
                saved: Option<&str>,
            ) -> (FieldSession, FakeField, FieldSessionUpdate) {
                let mut session = normal_session();
                let mut field = field_with_yank(before, saved);

                let mut prefix = String::new();
                let mut keys = keys.chars();
                let key = keys.next_back().unwrap();
                for (id, digit) in (1..).zip(keys) {
                    prefix.push(digit);
                    let response = field.type_char(&mut session, id, digit);

                    assert_eq!(response.decision, KeyHandlingDecision::Consume);
                    assert_eq!(response.update.ui_state.pending_input, prefix);
                    assert!(response.update.requests.is_empty());
                }

                let id = prefix.len() as u64 + 1;
                let response = field.type_char(&mut session, id, key);

                assert_eq!(response.decision, KeyHandlingDecision::Consume);
                assert!(response.update.ui_state.pending_input.is_empty());
                assert_eq!(response.update.ui_state.notice, None);
                let [snapshot] = response.update.requests.try_into().unwrap();
                assert!(matches!(
                    snapshot,
                    PlatformRequest::ReadFieldSnapshot { .. }
                ));

                let planned = field.fulfill(&mut session, snapshot);
                assert_eq!(planned.failure, None);

                (session, field, planned)
            }

            fn check(keys: &str, before: &str, saved: &str, after: &str) {
                let (mut session, mut field, planned) =
                    plan(before, keys, Some(saved));
                let [edit] = planned.requests.try_into().unwrap();
                assert!(matches!(
                    edit,
                    PlatformRequest::ReplaceRange { length: 0, .. }
                ));

                let inserted = field.fulfill(&mut session, edit);
                assert_eq!(inserted.failure, None);
                let [caret] = inserted.requests.try_into().unwrap();
                assert!(matches!(
                    caret,
                    PlatformRequest::SetSelection { length: 0, .. }
                ));

                let finished = field.fulfill(&mut session, caret);

                assert_unchanged_update(&finished);
                assert_eq!(
                    field.marked_text(),
                    after,
                    "{keys} on {before:?} with {saved:?}"
                );
                assert_unnamed_register(
                    &field,
                    saved,
                    RegisterStyle::Characterwise,
                );
                assert!(session.execution.pending_request().is_none());
            }

            fn run_keys(keys: &str, mut field: FakeField) -> FakeField {
                let mut session = normal_session();

                for (id, key) in (1..).zip(keys.chars()) {
                    let response = field.type_char(&mut session, id, key);
                    assert_eq!(response.decision, KeyHandlingDecision::Consume);
                    assert_eq!(response.update.failure, None);

                    let mut requests = VecDeque::from(response.update.requests);
                    while let Some(request) = requests.pop_front() {
                        if let Some(reply) =
                            field.execute(&mut session, request)
                        {
                            assert_eq!(reply.failure, None, "{keys}");
                            requests.extend(reply.requests);
                        }
                    }
                }

                assert_eq!(session.ui_state().mode, Mode::Normal);
                assert!(session.ui_state().pending_input.is_empty());
                assert!(session.execution.pending_request().is_none());
                field
            }

            #[test]
            fn independent_put_ignores_an_external_copy() {
                for (key, after) in [("p", "tone| wo"), ("P", "one| two")] {
                    let mut field =
                        run_keys("dw", FakeField::from_marked_text("|one two"));
                    field.clipboard = Some("cat".encode_utf16().collect());

                    let field = run_keys(key, field);

                    assert_eq!(field.marked_text(), after);
                    assert_eq!(
                        field.clipboard,
                        Some("cat".encode_utf16().collect())
                    );
                    assert_unnamed_register(
                        &field,
                        "one ",
                        RegisterStyle::Characterwise,
                    );
                }
            }

            #[test]
            fn put_queued_during_dw_uses_the_verified_deletion() {
                let (mut session, mut field, planned) =
                    plan("|one two", "dw", Some("prior"));
                let [deletion] = planned.requests.try_into().unwrap();

                let put = field.type_char(&mut session, 3, 'p');

                assert_eq!(put.decision, KeyHandlingDecision::Defer);
                assert!(put.update.requests.is_empty());
                assert_eq!(field.marked_text(), "|one two");
                assert_unnamed_register(
                    &field,
                    "prior",
                    RegisterStyle::Characterwise,
                );

                let deleted = field.fulfill(&mut session, deletion);

                assert_eq!(deleted.failure, None);
                assert_eq!(field.marked_text(), "|two");
                assert_unnamed_register(
                    &field,
                    "one ",
                    RegisterStyle::Characterwise,
                );
                let [discard, snapshot] = deleted.requests.try_into().unwrap();
                assert!(field.execute(&mut session, discard).is_none());
                assert!(field.retained.is_empty());

                let planned = field.fulfill(&mut session, snapshot);
                let [edit] = planned.requests.try_into().unwrap();
                let inserted = field.fulfill(&mut session, edit);
                let [caret] = inserted.requests.try_into().unwrap();
                let finished = field.fulfill(&mut session, caret);

                assert_unchanged_update(&finished);
                assert_eq!(field.marked_text(), "tone| wo");
                assert_unnamed_register(
                    &field,
                    "one ",
                    RegisterStyle::Characterwise,
                );
            }

            #[test]
            fn repeated_puts_reuse_the_yank_but_clear_the_count() {
                let field =
                    run_keys("yl2pP", FakeField::from_marked_text("a|bc"));

                assert_eq!(field.marked_text(), "abb|bbc");
                assert_unnamed_register(
                    &field,
                    "b",
                    RegisterStyle::Characterwise,
                );
            }

            mod visual {
                use super::*;
                use RegisterStyle::Characterwise;

                #[test]
                fn only_lowercase_put_saves_the_selection() {
                    for (keys, before, after, saved) in [
                        ("vlp", "a|bcd", "aca|td", "bc"),
                        ("vhP", "ab|cd", "aca|td", "cat"),
                        ("vh2p", "ab|cd", "acatca|td", "bc"),
                        ("vl2P", "a|bcd", "acatca|td", "cat"),
                        ("vj0p", "a|b\r\ncd", "aca|td", "b\r\nc"),
                        ("vj0P", "a|b\ncd", "aca|td", "cat"),
                    ] {
                        let field = field_with_yank(before, Some("cat"));

                        let field = run_keys(keys, field);

                        assert_eq!(
                            field.marked_text(),
                            after,
                            "{keys} on {before:?}"
                        );
                        assert_unnamed_register(&field, saved, Characterwise);
                    }
                }

                #[test]
                fn caret_tracks_the_inserted_graphemes() {
                    for (keys, before, source, after, saved) in [
                        ("vp", "a|😀d", "e\u{301}", "a|e\u{301}d", "😀"),
                        ("vlP", "a|bcd", "x\ny", "a|x\nyd", "x\ny"),
                        ("vlp", "a|bcd", "bc", "ab|cd", "bc"),
                    ] {
                        let field = field_with_yank(before, Some(source));

                        let field = run_keys(keys, field);

                        assert_eq!(
                            field.marked_text(),
                            after,
                            "{keys} on {before:?}"
                        );
                        assert_unnamed_register(&field, saved, Characterwise);
                    }
                }

                fn pending_put() -> (FieldSession, FakeField, PlatformRequest) {
                    let mut field = field_with_yank("a|bc|d", Some("cat"));
                    let mut session = normal_session();
                    session.mode = test_support::visual_mode(1, 2);

                    let put = field.type_char(&mut session, 1, 'p');
                    let [snapshot] = put.update.requests.try_into().unwrap();
                    let planned = field.fulfill(&mut session, snapshot);
                    let [edit] = planned.requests.try_into().unwrap();

                    assert_eq!(
                        planned.ui_state.mode,
                        test_support::visual_mode(1, 2)
                    );
                    assert_unnamed_register(&field, "cat", Characterwise);
                    (session, field, edit)
                }

                #[test]
                fn queued_put_reads_the_displaced_text() {
                    let (mut session, mut field, edit) = pending_put();
                    let queued = field.type_char(&mut session, 2, 'p');
                    assert_eq!(queued.decision, KeyHandlingDecision::Defer);

                    let edited = field.fulfill(&mut session, edit);

                    assert_eq!(edited.ui_state.mode, Mode::Normal);
                    assert_unnamed_register(&field, "bc", Characterwise);
                    let [caret] = edited.requests.try_into().unwrap();
                    let corrected = field.fulfill(&mut session, caret);
                    assert_eq!(field.marked_text(), "aca|td");

                    let [discard, snapshot] =
                        corrected.requests.try_into().unwrap();
                    assert!(field.execute(&mut session, discard).is_none());
                    let planned = field.fulfill(&mut session, snapshot);
                    let [edit] = planned.requests.try_into().unwrap();
                    let inserted = field.fulfill(&mut session, edit);
                    let [caret] = inserted.requests.try_into().unwrap();
                    let finished = field.fulfill(&mut session, caret);

                    assert_unchanged_update(&finished);
                    assert_eq!(field.marked_text(), "acatb|cd");
                    assert_unnamed_register(&field, "bc", Characterwise);
                }

                #[test]
                fn stale_or_unverified_replies_preserve_the_yank() {
                    let (mut session, mut field, edit) = pending_put();
                    let PlatformRequest::ReplaceRange {
                        session_id,
                        operation_id,
                        ..
                    } = edit
                    else {
                        panic!("expected a Visual replacement");
                    };

                    let stale = field.reply_to_replacement(
                        &mut session,
                        session_id,
                        OperationId(operation_id.0 + 1),
                    );

                    assert_eq!(stale.failure, None);
                    assert!(stale.requests.is_empty());
                    assert_unnamed_register(&field, "cat", Characterwise);

                    // The host reports the original selection unchanged.
                    let failed = field.reply_to_replacement(
                        &mut session,
                        session_id,
                        operation_id,
                    );

                    assert_eq!(
                        failed.failure,
                        Some(FieldSessionFailure::ReplacementReadbackMismatch)
                    );
                    assert!(session.is_retired());
                    assert_unnamed_register(&field, "cat", Characterwise);
                }
            }

            fn single_line_field(before: &str) -> FakeField {
                let mut field = FakeField::from_marked_text(before);
                field.facts.is_multiline = false;
                field
            }

            mod single_line {
                use super::*;

                #[test]
                fn puts_a_deleted_line_back_into_the_empty_field() {
                    let field = run_keys("ddp", single_line_field("|hello"));

                    assert_eq!(field.marked_text(), "hell|o");
                    assert_unnamed_register(
                        &field,
                        "hello",
                        RegisterStyle::Linewise,
                    );
                }

                #[test]
                fn puts_linewise_yanks_at_the_caret_without_separators() {
                    for (keys, after) in [
                        ("yyp", "abab|cc"),
                        ("yyP", "aab|cbc"),
                        ("yy2p", "ababcab|cc"),
                        ("yy2P", "aabcab|cbc"),
                    ] {
                        let field = run_keys(keys, single_line_field("a|bc"));

                        assert_eq!(field.marked_text(), after, "{keys}");
                        assert_unnamed_register(
                            &field,
                            "abc",
                            RegisterStyle::Linewise,
                        );
                    }
                }

                #[test]
                fn flattening_a_put_preserves_the_yank_for_another_field() {
                    for (keys, style, after) in [
                        ("2yy", RegisterStyle::Linewise, "xy\n|a\r\nb"),
                        ("vjy", RegisterStyle::Characterwise, "x|a\r\nby"),
                    ] {
                        let source = run_keys(
                            keys,
                            FakeField::from_marked_text("|a\r\nb"),
                        );
                        let mut single = single_line_field("|xy");
                        single.registers = source.registers;

                        let single = run_keys("2p", single);

                        assert_eq!(single.marked_text(), "xa ba |by", "{keys}");
                        assert_unnamed_register(&single, "a\r\nb", style);

                        let mut multi = FakeField::from_marked_text("|xy");
                        multi.registers = single.registers;
                        let multi = run_keys("p", multi);

                        assert_eq!(multi.marked_text(), after, "{keys}");
                    }
                }
            }

            mod linewise {
                use super::*;

                mod visual {
                    use super::*;

                    #[test]
                    fn surrounds_inserted_lines_even_at_line_boundaries() {
                        for (keys, after, displaced) in [
                            ("yyjvlp", "cat\na\n|cat\nd", "bc"),
                            ("yyj0vlp", "cat\n\n|cat\ncd", "ab"),
                            ("yyj$vhp", "cat\nab\n|cat\n", "cd"),
                            ("yyj0v3lp", "cat\n\n|cat\n", "abcd"),
                            ("yyjvl2p", "cat\na\n|cat\ncat\nd", "bc"),
                        ] {
                            let field =
                                FakeField::from_marked_text("c|at\nabcd");

                            let field = run_keys(keys, field);

                            assert_eq!(field.marked_text(), after, "{keys}");
                            assert_unnamed_register(
                                &field,
                                displaced,
                                RegisterStyle::Characterwise,
                            );
                        }
                    }

                    #[test]
                    fn lowercase_put_saves_the_displaced_line_break() {
                        let field =
                            FakeField::from_marked_text("c|at\nab\r\ncd");

                        let field = run_keys("yyjvj0p", field);

                        assert_eq!(field.marked_text(), "cat\na\n|cat\nd");
                        assert_unnamed_register(
                            &field,
                            "b\r\nc",
                            RegisterStyle::Characterwise,
                        );
                    }

                    #[test]
                    fn uppercase_put_preserves_the_linewise_yank() {
                        check(
                            "yyjlvhP",
                            "c|at\nabcd",
                            "cat",
                            "cat\na\n|cat\nd",
                        );
                        check(
                            "2yy2jvl2P",
                            " | cat\ndog\nabcd",
                            "  cat\ndog",
                            "  cat\ndog\na\n  |cat\ndog\n  cat\ndog\nd",
                        );
                    }

                    #[test]
                    fn caret_stays_on_an_empty_or_blank_inserted_line() {
                        check("yyjvlP", "|\nabcd", "", "\n\n|\ncd");
                        check("yyjvlP", " |  \nabcd", "   ", "   \na\n  | \nd");
                    }

                    #[test]
                    fn putting_on_an_empty_middle_line_saves_its_newline() {
                        let field = FakeField::from_marked_text("c|at\n\nend");

                        let field = run_keys("yyjvp", field);

                        assert_eq!(field.marked_text(), "cat\n\n|cat\nend");
                        assert_unnamed_register(
                            &field,
                            "\n",
                            RegisterStyle::Characterwise,
                        );
                    }

                    #[test]
                    fn putting_at_empty_eof_preserves_the_yank() {
                        check("yyjvp", "c|at\n", "cat", "cat\n\n|cat\n");
                    }
                }

                fn check(keys: &str, before: &str, saved: &str, after: &str) {
                    let field =
                        run_keys(keys, FakeField::from_marked_text(before));

                    assert_eq!(
                        field.marked_text(),
                        after,
                        "{keys} on {before:?}"
                    );
                    assert_unnamed_register(
                        &field,
                        saved,
                        RegisterStyle::Linewise,
                    );
                }

                #[test]
                fn puts_above_or_below_and_skips_indentation() {
                    check("yyp", "  c|at", "  cat", "  cat\n  |cat");
                    check(
                        "yyP",
                        "\t  |cat\ntwo",
                        "\t  cat",
                        "\t  |cat\n\t  cat\ntwo",
                    );
                    check(
                        "yyjp",
                        "o|ne\ntwo\nend",
                        "one",
                        "one\ntwo\n|one\nend",
                    );
                }

                #[test]
                fn puts_a_deleted_line_without_duplicating_its_separator() {
                    check("ddp", "|one\ntwo", "one", "two\n|one");
                    check("ddP", "one\nt|wo", "two", "|two\none");
                    check("ddp", "|one", "one", "\n|one");
                }

                #[test]
                fn put_queued_during_dd_uses_the_verified_deletion() {
                    check_queued_put(
                        FakeField::from_marked_text("|one\ntwo"),
                        "|two",
                        "two\n|one",
                    );
                    check_queued_put(single_line_field("|one"), "|", "on|e");
                }

                fn check_queued_put(
                    mut field: FakeField,
                    after_delete: &str,
                    after_put: &str,
                ) {
                    let mut session = normal_session();
                    field.type_char(&mut session, 1, 'd');
                    let delete = field.type_char(&mut session, 2, 'd');
                    let [snapshot] = delete.update.requests.try_into().unwrap();
                    let planned = field.fulfill(&mut session, snapshot);
                    let [deletion] = planned.requests.try_into().unwrap();

                    let put = field.type_char(&mut session, 3, 'p');

                    assert_eq!(put.decision, KeyHandlingDecision::Defer);
                    assert!(put.update.requests.is_empty());
                    assert_eq!(
                        field.registers.put_source(RegisterTarget::Default),
                        None
                    );

                    let deleted = field.fulfill(&mut session, deletion);
                    let [discard, snapshot] =
                        deleted.requests.try_into().unwrap();
                    assert!(field.execute(&mut session, discard).is_none());
                    assert!(field.retained.is_empty());
                    assert_eq!(field.marked_text(), after_delete);

                    let planned = field.fulfill(&mut session, snapshot);
                    let [edit] = planned.requests.try_into().unwrap();
                    let inserted = field.fulfill(&mut session, edit);
                    let [caret] = inserted.requests.try_into().unwrap();
                    let finished = field.fulfill(&mut session, caret);

                    assert_unchanged_update(&finished);
                    assert_eq!(field.marked_text(), after_put);
                    assert_unnamed_register(
                        &field,
                        "one",
                        RegisterStyle::Linewise,
                    );
                }

                #[test]
                fn counted_put_lands_on_the_first_line_of_the_first_copy() {
                    check("yy2P", "c|at", "cat", "|cat\ncat\ncat");
                    check(
                        "2yy2p",
                        "|  a\nb\nc",
                        "  a\nb",
                        "  a\n  |a\nb\n  a\nb\nb\nc",
                    );
                }

                #[test]
                fn empty_and_blank_lines_keep_the_caret_on_the_inserted_line() {
                    check("yyP", "|", "", "|\n");
                    check("yyp", "a\n|\nb", "", "a\n\n|\nb");
                    check("yy2p", "|  \nend", "  ", "  \n | \n  \nend");
                    check(
                        "2yyP",
                        "|\n\tcat\nnext",
                        "\n\tcat",
                        "|\n\tcat\n\n\tcat\nnext",
                    );
                }

                #[test]
                fn inserts_lf_and_preserves_existing_crlf_separators() {
                    check(
                        "2yyp",
                        "a|😀\r\nb\r\nc",
                        "a😀\r\nb",
                        "a😀\n|a😀\r\nb\r\nb\r\nc",
                    );
                }

                #[test]
                fn counted_put_limit_includes_the_separator_per_copy() {
                    // One letter plus LF exceeds a million units at this count.
                    check("yy500001p", "|a", "a", "|a");
                }
            }

            #[test]
            fn puts_before_or_after_and_lands_on_the_last_inserted_grapheme() {
                check("p", "a|bc", "xyz", "abxy|zc");
                check("P", "a|bc", "xyz", "axy|zbc");
                check("2p", "a|bc", "xy", "abxyx|yc");
                check("2P", "a|bc", "xy", "axyx|ybc");
                check("p", "a|😀c", "xe\u{301}", "a😀x|e\u{301}c");
                check("P", "a|e\u{301}c", "x😀", "ax|😀e\u{301}c");
            }

            #[test]
            fn after_stays_on_the_destination_line_even_when_empty() {
                check("p", "a|b\ncd", "xy", "abx|y\ncd");
                check("p", "a\r\n|\r\nb", "xy", "a\r\nx|y\r\nb");
                check("p", "a\n|", "xy", "a\nx|y");
                check("p", "|", "xy", "x|y");
            }

            #[test]
            fn multiline_put_lands_at_the_start_of_the_first_copy() {
                check("p", "a|bc", "xy\nzw", "ab|xy\nzwc");
                check("P", "a|bc", "xy\r\nzw", "a|xy\r\nzwbc");
                check("2p", "a|bc", "xy\nzw", "ab|xy\nzwxy\nzwc");
                check("p", "a|bc", "xy\n", "ab|xy\nc");
            }

            #[test]
            fn leading_newline_clamps_the_caret_to_the_destination_line() {
                check("p", "a|bc", "\nzw", "a|b\nzwc");
                check("P", "a|bc", "\r\nzw", "|a\r\nzwbc");
                check("P", "a\n|bc", "\nzw", "a\n|\nzwbc");
                check("p", "a|😀c", "\rzw", "a|😀\rzwc");
            }

            #[test]
            fn missing_or_empty_register_requests_no_edit() {
                for saved in [None, Some("")] {
                    let (session, field, finished) = plan("a|bc", "p", saved);

                    assert_unchanged_update(&finished);
                    assert_eq!(field.marked_text(), "a|bc");
                    assert!(session.execution.pending_request().is_none());
                }
            }

            #[test]
            fn counted_put_over_the_utf16_limit_requests_no_edit() {
                // Each copy is one grapheme but two UTF-16 units.
                let (session, field, finished) =
                    plan("a|bc", "500001P", Some("😀"));

                assert_unchanged_update(&finished);
                assert_eq!(field.marked_text(), "a|bc");
                assert_unnamed_register(
                    &field,
                    "😀",
                    RegisterStyle::Characterwise,
                );
                assert!(session.execution.pending_request().is_none());
            }
        }

        mod replacement {
            use super::*;

            fn plan(
                before: &str,
                keys: &str,
            ) -> (FieldSession, FakeField, FieldSessionUpdate) {
                let mut session = normal_session();
                let mut field = FakeField::from_marked_text(before);
                let target_id = keys.chars().count() as u64;
                let mut keys = keys.chars();
                let target = keys.next_back().unwrap();

                for (id, key) in (1..).zip(keys) {
                    let response = field.type_char(&mut session, id, key);
                    assert_eq!(response.decision, KeyHandlingDecision::Consume);
                    let mut update = response.update;
                    while !update.requests.is_empty() {
                        let [request] = update.requests.try_into().unwrap();
                        update = field.fulfill(&mut session, request);
                    }
                    assert_eq!(update.failure, None);
                }

                let response = field.type_char(&mut session, target_id, target);
                assert_eq!(response.decision, KeyHandlingDecision::Consume);
                assert_eq!(response.update.failure, None);

                let [snapshot] = response.update.requests.try_into().unwrap();
                assert!(matches!(
                    snapshot,
                    PlatformRequest::ReadFieldSnapshot { .. }
                ));

                let planned = field.fulfill(&mut session, snapshot);
                assert_eq!(planned.failure, None);

                (session, field, planned)
            }

            #[test]
            fn normal_replaces_whole_graphemes_and_lands_on_the_last_one() {
                for (before, keys, after) in [
                    ("o|ne two", "rx", "o|xe two"),
                    ("o|ne two", "3rx", "oxx|xtwo"),
                    ("a|bc!", "2r😀", "a😀|😀!"),
                    ("a|😀b", "rx", "a|xb"),
                    ("|e\u{301}a", "rx", "|xa"),
                    ("a|👩‍💻b", "2rx", "ax|x"),
                    ("|abc", "ra", "|abc"),
                ] {
                    let (mut session, mut field, plan) = plan(before, keys);
                    let [edit] = plan.requests.try_into().unwrap();

                    let edited = field.fulfill(&mut session, edit);
                    let [caret] = edited.requests.try_into().unwrap();
                    let finished = field.fulfill(&mut session, caret);

                    assert_unchanged_update(&finished);
                    assert_eq!(
                        field.marked_text(),
                        after,
                        "{keys} on {before:?}"
                    );
                }
            }

            #[test]
            fn insufficient_characters_leave_the_entire_line_untouched() {
                for (before, keys) in [
                    ("|", "rx"),
                    ("o|ne", "3rx"),
                    ("o|ne\ntwo", "3rx"),
                    ("|😀\r\ntwo", "2rx"),
                ] {
                    let (mut session, field, plan) = plan(before, keys);

                    assert_unchanged_update(&plan);
                    assert_eq!(field.marked_text(), before);
                    assert_eq!(
                        press_char(&mut session, 10, 'i').update.ui_state.mode,
                        Mode::Insert
                    );
                }
            }

            #[test]
            fn visual_preserves_line_breaks_and_lands_at_selection_start() {
                for (before, keys, after) in [
                    ("|one two", "vwrx", "|xxxxxwo"),
                    ("one |two", "vbrx", "|xxxxxwo"),
                    ("|one two", "v2l4rx", "|xxx two"),
                    ("o|ne\ntwo", "vjrx", "o|xx\nxxo"),
                    ("o|ne\rtwo", "vjrx", "o|xx\rxxo"),
                    ("o|ne\r\ntwo", "vjrx", "o|xx\r\nxxo"),
                    ("o|ne\n\ntwo", "v2jrx", "o|xx\n\nxxo"),
                ] {
                    let (mut session, mut field, plan) = plan(before, keys);
                    assert!(matches!(plan.ui_state.mode, Mode::Visual(_)));
                    let [edit] = plan.requests.try_into().unwrap();

                    let edited = field.fulfill(&mut session, edit);
                    assert_eq!(edited.ui_state.mode, Mode::Normal);
                    let [caret] = edited.requests.try_into().unwrap();
                    let finished = field.fulfill(&mut session, caret);

                    assert_unchanged_update(&finished);
                    assert_eq!(
                        field.marked_text(),
                        after,
                        "{keys} on {before:?}"
                    );
                }
            }

            #[test]
            fn stale_replies_cannot_release_input_before_caret_verification() {
                let (mut session, mut field, plan) = plan("a|bc!", "2r😀");
                let [
                    edit @ PlatformRequest::ReplaceRange {
                        session_id,
                        operation_id,
                        start: Utf16Offset(1),
                        length: 2,
                        ..
                    },
                ]: [_; 1] = plan.requests.try_into().unwrap()
                else {
                    panic!("expected a two-unit replacement");
                };
                let queued = field.type_char(&mut session, 4, 'i');
                assert_eq!(queued.decision, KeyHandlingDecision::Defer);

                for (id, op) in [
                    (FieldSessionId(session_id.0 + 1), operation_id),
                    (session_id, OperationId(operation_id.0 + 1)),
                ] {
                    let stale =
                        field.reply_to_replacement(&mut session, id, op);
                    assert_unchanged_update(&stale);
                }

                let edited = field.fulfill(&mut session, edit);
                assert_eq!(field.marked_text(), "a😀😀|!");
                let [
                    caret @ PlatformRequest::SetSelection {
                        start: Utf16Offset(3),
                        length: 0,
                        ..
                    },
                ]: [_; 1] = edited.requests.try_into().unwrap()
                else {
                    panic!("expected only the Vim caret correction");
                };

                let duplicate = field.reply_to_replacement(
                    &mut session,
                    session_id,
                    operation_id,
                );
                assert_unchanged_update(&duplicate);

                let finished = field.fulfill(&mut session, caret);

                assert_eq!(field.marked_text(), "a😀|😀!");
                assert_eq!(finished.ui_state.mode, Mode::Insert);
                assert_eq!(finished.failure, None);
                assert_only_discard(&finished, InputId(4));
            }

            #[test]
            fn unverified_replacement_retires_and_discards_queued_input() {
                use FieldSessionFailure::ReplacementReadbackMismatch;

                for (observed, failure) in [
                    (Ok("a|b"), ReplacementReadbackMismatch),
                    (Ok("|xb"), ReplacementReadbackMismatch),
                    (Ok("x|b|"), ReplacementReadbackMismatch),
                    (
                        Err(FieldSnapshotFailure::AcquisitionFailed),
                        FieldSessionFailure::SnapshotAcquisitionFailed,
                    ),
                    (
                        Err(FieldSnapshotFailure::TargetUnavailable),
                        FieldSessionFailure::FieldTargetUnavailable,
                    ),
                ] {
                    let (mut session, mut field, plan) = plan("|ab", "rx");
                    let [
                        PlatformRequest::ReplaceRange {
                            session_id,
                            operation_id,
                            ..
                        },
                    ]: [_; 1] = plan.requests.try_into().unwrap()
                    else {
                        panic!("expected a replacement");
                    };
                    let queued = field.type_char(&mut session, 3, 'w');
                    assert_eq!(queued.decision, KeyHandlingDecision::Defer);
                    let observed_field;
                    let readback = match observed {
                        Ok(marked) => {
                            observed_field =
                                FakeField::from_marked_text(marked);
                            Ok(observed_field.snapshot())
                        }
                        Err(error) => Err(error),
                    };

                    let update = session.handle_replacement_reply(
                        ReplacementReply {
                            session_id,
                            operation_id,
                            readback,
                        },
                        &mut field.registers,
                    );

                    assert_eq!(update.failure, Some(failure));
                    assert!(session.is_retired());
                    assert_only_discard(&update, InputId(3));
                }
            }
        }

        mod x_command {
            use super::*;

            #[test]
            fn x_deletes_one_grapheme_and_stays_in_normal_mode() {
                let mut session = normal_session();
                let mut field = FakeField::from_marked_text("a|👩‍💻bc");

                let command = field.type_char(&mut session, 1, 'x');
                assert_eq!(command.decision, KeyHandlingDecision::Consume);
                let [snapshot] = command.update.requests.try_into().unwrap();
                let planned = field.fulfill(&mut session, snapshot);

                let [
                    deletion @ PlatformRequest::DeleteRange {
                        start: Utf16Offset(1),
                        length: 5,
                        ..
                    },
                ]: [_; 1] = planned.requests.try_into().unwrap()
                else {
                    panic!("expected deletion of the emoji under the cursor");
                };
                let finished = field.fulfill(&mut session, deletion);

                assert_eq!(finished.failure, None);
                assert!(finished.requests.is_empty());
                assert_eq!(finished.ui_state.mode, Mode::Normal);
                assert_eq!(field.marked_text(), "a|bc");
            }

            #[test]
            fn counted_x_clamps_before_crlf_and_restores_the_caret() {
                let mut session = normal_session();
                let mut field = FakeField::from_marked_text("a😀|bc\r\nnext");

                let prefix = field.type_char(&mut session, 1, '9');
                assert!(prefix.update.requests.is_empty());
                assert_eq!(prefix.update.ui_state.pending_input, "9");

                let command = field.type_char(&mut session, 2, 'x');
                assert!(command.update.ui_state.pending_input.is_empty());
                let [snapshot] = command.update.requests.try_into().unwrap();
                let mut update = field.fulfill(&mut session, snapshot);

                while !update.requests.is_empty() {
                    let [request] = update.requests.try_into().unwrap();
                    update = field.fulfill(&mut session, request);
                    assert_eq!(update.failure, None);
                }

                assert_eq!(field.marked_text(), "a|😀\r\nnext");
                assert_eq!(update.ui_state.mode, Mode::Normal);
            }

            #[test]
            fn x_on_an_empty_line_preserves_the_register_without_an_edit() {
                let mut session = normal_session();
                let mut field = field_with_yank("one\n|\ntwo", Some("prior"));

                let command = field.type_char(&mut session, 1, 'x');
                let [snapshot @ PlatformRequest::ReadFieldSnapshot { .. }]: [_;
                    1] = command.update.requests.try_into().unwrap()
                else {
                    panic!("expected x to request a snapshot");
                };
                let finished = field.fulfill(&mut session, snapshot);

                assert_eq!(finished.failure, None);
                assert!(finished.requests.is_empty());
                assert_eq!(finished.ui_state.mode, Mode::Normal);
                assert_eq!(field.marked_text(), "one\n|\ntwo");
                assert_unnamed_register(
                    &field,
                    "prior",
                    RegisterStyle::Characterwise,
                );
            }
        }

        mod inner_text_object_examples {
            use super::*;

            fn check(keys: &str, before: &str, after: &str, mode: Mode) {
                let case =
                    format!("{keys} on {before:?} => {after:?} in {mode:?}");
                eprintln!("{case}");
                let mut field = FakeField::from_marked_text(before);
                let mut session = normal_session();
                let final_key_id = keys.chars().count() as u64;

                for (id, key) in (1..).zip(keys.chars()) {
                    let response = field.type_char(&mut session, id, key);
                    let mut update = response.update;
                    assert_eq!(
                        response.decision,
                        KeyHandlingDecision::Consume,
                        "{case}, key {key}"
                    );
                    assert_eq!(update.failure, None, "{case}, key {key}");

                    if id == final_key_id {
                        assert!(
                            matches!(
                                update.requests.as_slice(),
                                [PlatformRequest::ReadFieldSnapshot { .. }]
                            ),
                            "{case}: expected snapshot after {key}, got {:?}",
                            update.requests
                        );
                    } else {
                        assert!(
                            update.requests.is_empty(),
                            "{case}: prefix {key} requested work"
                        );
                        assert_eq!(
                            update.ui_state.mode,
                            Mode::Normal,
                            "{case}: prefix {key}"
                        );
                    }

                    while !update.requests.is_empty() {
                        let [request] =
                            update.requests.try_into().expect(&case);
                        update = field.fulfill(&mut session, request);
                        assert_eq!(update.failure, None, "{case}");
                    }
                }

                assert_eq!(
                    (field.marked_text(), session.ui_state().mode),
                    (after.to_owned(), mode),
                    "{case}"
                );
            }

            // Each row is a separate cargo test so one failure can't hide later examples.
            macro_rules! example {
                ($name:ident, $keys:literal, $before:literal, $after:literal, $mode:ident) => {
                    #[test]
                    fn $name() {
                        check($keys, $before, $after, Mode::$mode);
                    }
                };
            }

            example!(
                delete_inside_word,
                "diw",
                "say (he|llo), please",
                "say (|), please",
                Normal
            );
            example!(
                change_inside_word,
                "ciw",
                "say (he|llo), please",
                "say (|), please",
                Insert
            );
            example!(delete_spaces, "diw", "one |  two", "one|two", Normal);
            example!(change_spaces, "ciw", "one |  two", "one|two", Insert);
            example!(
                delete_mixed_blanks,
                "diw",
                "one |\t two",
                "one|two",
                Normal
            );
            example!(delete_punctuation, "diw", "foo:|:bar", "foo|bar", Normal);
            example!(
                delete_underscore_word,
                "diw",
                "foo|_bar baz",
                "| baz",
                Normal
            );
            example!(delete_emoji_run, "diw", "a|😀😀b", "a|b", Normal);
            example!(delete_final_word, "diw", "one t|wo", "one| ", Normal);
            example!(change_final_word, "ciw", "one t|wo", "one |", Insert);
            example!(
                delete_on_empty_line,
                "diw",
                "one\n|\ntwo",
                "one\n|\ntwo",
                Normal
            );
            example!(
                change_on_empty_line,
                "ciw",
                "one\n|\ntwo",
                "one\n|\ntwo",
                Insert
            );
            example!(
                count_intervening_spaces,
                "d2iw",
                "o|ne   two!",
                "|two!",
                Normal
            );
            example!(count_next_word, "d3iw", "o|ne   two!", "|!", Normal);
            example!(count_across_line_break, "d2iw", "on|e\ntwo", "|", Normal);
            example!(count_next_indent, "d2iw", "on|e\n  two", "|two", Normal);

            example!(
                delete_through_empty_line,
                "2diw",
                "o|ne\n\ntwo three",
                "|two three",
                Normal
            );
            example!(
                change_through_empty_line,
                "2ciw",
                "o|ne\n\ntwo three",
                "|\ntwo three",
                Insert
            );
            example!(
                preserve_prefix_before_empty_line,
                "2diw",
                "hello o|ne\n\ntwo three",
                "hello| \ntwo three",
                Normal
            );
            example!(
                stop_at_first_of_two_empty_lines,
                "2diw",
                "o|ne\n\n\ntwo three",
                "|\ntwo three",
                Normal
            );
            example!(
                extend_past_two_empty_lines,
                "3diw",
                "o|ne\n\n\ntwo three",
                "| three",
                Normal
            );
            example!(
                extend_through_three_empty_lines,
                "3ciw",
                "o|ne\n\n\n\ntwo three",
                "|\ntwo three",
                Insert
            );
            example!(
                count_from_empty_line_into_word,
                "2diw",
                "one\n|\ntwo three",
                "one\n| three",
                Normal
            );
            example!(
                count_from_empty_line_into_indent,
                "2ciw",
                "one\n|\n  two three",
                "one\n|two three",
                Insert
            );
            example!(
                count_from_empty_line_into_another_empty_line,
                "2diw",
                "one\n|\n\ntwo three",
                "one\n|two three",
                Normal
            );

            example!(
                delete_inner_backtick,
                "di`",
                "a `b|ar` `baz` z",
                "a `|` `baz` z",
                Normal
            );
            example!(
                change_inner_backtick,
                "ci`",
                "a `b|ar` `baz` z",
                "a `|` `baz` z",
                Insert
            );
            example!(
                counted_delete_inner_backtick,
                "2di`",
                "a `b|ar` `baz` z",
                "a | `baz` z",
                Normal
            );
            example!(
                counted_change_inner_backtick,
                "2ci`",
                "a `b|ar` `baz` z",
                "a | `baz` z",
                Insert
            );
            example!(
                delete_inner_backtick_stops_at_line_break,
                "di`",
                "a `b|ar\nbaz` z",
                "a `b|ar\nbaz` z",
                Normal
            );
            example!(
                change_inner_backtick_stops_at_line_break,
                "ci`",
                "a `b|ar\nbaz` z",
                "a `b|ar\nbaz` z",
                Normal
            );

            example!(
                delete_inner_quote,
                "di\"",
                r#"say "he|llo""#,
                r#"say "|""#,
                Normal
            );
            example!(
                change_inner_quote,
                "ci\"",
                r#"say "he|llo""#,
                r#"say "|""#,
                Insert
            );
            example!(
                delete_smart_quote,
                "di\"",
                "say “he|llo”",
                "say “|”",
                Normal
            );
            example!(
                change_empty_smart_quote,
                "ci\"",
                "say |“”",
                "say “|”",
                Insert
            );
            example!(
                counted_delete_inner_quote,
                "2di\"",
                r#""o|ne" "two""#,
                r#"| "two""#,
                Normal
            );
            example!(
                delete_empty_quote,
                "di\"",
                r#"a |"" z"#,
                r#"a "|" z"#,
                Normal
            );
            example!(
                change_empty_quote,
                "ci\"",
                r#"a |"" z"#,
                r#"a "|" z"#,
                Insert
            );
            example!(
                delete_quote_on_another_line,
                "di\"",
                "|x\n\"two\"",
                "|x\n\"two\"",
                Normal
            );
            example!(
                change_quote_on_another_line,
                "ci\"",
                "|x\n\"two\"",
                "|x\n\"two\"",
                Normal
            );
        }

        #[test]
        fn delete_till_matches_neovim_text_and_caret() {
            for (keys, initial, expected) in [
                ("dt,", "|a,b", "|,b"),
                ("dT,", "a,bc|d", "a,|d"),
                ("dT,", "a,|b", "a,|b"),
                ("d2t,", "|a,b,c", "|,c"),
                ("d2T,", "a,b,|c", "a,|c"),
            ] {
                let mut session = normal_session();
                let mut field = FakeField::from_marked_text(initial);
                let case = format!("{keys} on {initial}");

                for (id, key) in (1..).zip(keys.chars()) {
                    let response = field.type_char(&mut session, id, key);
                    assert_eq!(
                        response.decision,
                        KeyHandlingDecision::Consume,
                        "{case}"
                    );
                    let mut update = response.update;

                    if key == ',' {
                        assert!(
                            matches!(
                                update.requests.as_slice(),
                                [PlatformRequest::ReadFieldSnapshot { .. }]
                            ),
                            "{case}"
                        );
                    } else {
                        assert!(update.requests.is_empty(), "{case}");
                    }

                    while !update.requests.is_empty() {
                        assert_eq!(update.failure, None, "{case}");
                        let [request] =
                            update.requests.try_into().expect(&case);
                        update = field.fulfill(&mut session, request);
                    }
                    assert_eq!(update.failure, None, "{case}");
                }

                assert_eq!(field.marked_text(), expected, "{case}");
                assert_eq!(session.ui_state().mode, Mode::Normal, "{case}");
            }
        }

        mod vertical_motion {
            use super::*;

            fn check_keys(
                keys: &str,
                initial: &str,
                expected: &str,
                mode: Mode,
            ) {
                let mut session = normal_session();
                let mut field = FakeField::from_marked_text(initial);

                for (id, key) in (1..).zip(keys.chars()) {
                    let response = match key {
                        '\x1b' => escape(&mut session, id),
                        _ => field.type_char(&mut session, id, key),
                    };
                    assert_eq!(response.decision, KeyHandlingDecision::Consume);
                    let mut update = response.update;
                    if matches!(key, 'j' | 'k') {
                        assert!(
                            matches!(
                                update.requests.as_slice(),
                                [PlatformRequest::ReadFieldSnapshot { .. }]
                            ),
                            "{keys}: {key} should request a snapshot"
                        );
                    }

                    while !update.requests.is_empty() {
                        assert_eq!(update.failure, None);
                        let [request] = update.requests.try_into().unwrap();
                        update = field.fulfill(&mut session, request);
                    }
                    assert_eq!(update.failure, None);
                }

                assert_eq!(field.marked_text(), expected);
                assert_eq!(session.ui_state().mode, mode);
            }

            #[test]
            fn k_moves_to_the_same_column_on_the_previous_line() {
                check_keys("k", "abc\nd|ef", "a|bc\ndef", Mode::Normal);
            }

            #[test]
            fn ck_keeps_the_upper_lines_indent_and_enters_insert() {
                check_keys(
                    "ck",
                    "  one\n    t|wo\nthree",
                    "  |\nthree",
                    Mode::Insert,
                );
            }

            #[test]
            fn dk_deletes_both_lines_and_restores_the_column() {
                check_keys("dk", "one\nt|wo\nthree", "t|hree", Mode::Normal);
            }

            #[test]
            fn blocked_dk_on_the_first_line_allows_the_next_motion() {
                check_keys("dkl", "a|bc\ndef", "ab|c\ndef", Mode::Normal);
            }

            #[test]
            fn j_moves_to_the_same_column_on_the_next_line() {
                check_keys("j", "a|bc\ndef", "abc\nd|ef", Mode::Normal);
            }

            #[test]
            fn two_j_presses_remember_the_column_across_a_short_line() {
                check_keys(
                    "jj",
                    "abcd|ef\nxy\nABCDEF",
                    "abcdef\nxy\nABCD|EF",
                    Mode::Normal,
                );
            }

            #[test]
            fn dollar_keeps_j_at_line_end_across_a_short_line() {
                check_keys(
                    "$jj",
                    "|abc\nx\nabcdef",
                    "abc\nx\nabcde|f",
                    Mode::Normal,
                );
            }

            #[test]
            fn dollar_keeps_counted_k_at_line_end() {
                check_keys(
                    "$2k",
                    "abcdef\nx\n|abc",
                    "abcde|f\nx\nabc",
                    Mode::Normal,
                );
            }

            #[test]
            fn dd_after_dollar_lands_at_the_end_of_the_surviving_line() {
                check_keys("$dd", "|one\nabcdef", "abcde|f", Mode::Normal);
                check_keys("$dd", "abcdef\n|one", "abcde|f", Mode::Normal);
                check_keys(
                    "$2dd",
                    "|one\ntwo\nabcdef",
                    "abcde|f",
                    Mode::Normal,
                );
            }

            #[test]
            fn dj_after_dollar_lands_at_the_end_of_the_next_line() {
                check_keys("$dj", "|one\ntwo\nabcdef", "abcde|f", Mode::Normal);
            }

            #[test]
            fn dk_after_dollar_at_eof_lands_at_the_end_of_the_previous_line() {
                check_keys("$dk", "abcdef\none\n|two", "abcde|f", Mode::Normal);
            }

            #[test]
            fn j_after_dollar_dd_uses_the_column_where_dd_landed() {
                check_keys(
                    "$ddj",
                    "|one\nabcdef\nabcdefgh",
                    "abcdef\nabcde|fgh",
                    Mode::Normal,
                );
            }

            #[test]
            fn h_after_dollar_restores_a_numeric_column() {
                check_keys(
                    "$hjj",
                    "|abc\nx\nabcdef",
                    "abc\nx\na|bcdef",
                    Mode::Normal,
                );
            }

            #[test]
            fn visual_dollar_keeps_j_past_the_last_grapheme() {
                let selection = VisualSelection::at(Utf16Offset(0))
                    .with_cursor(Utf16Offset(12));

                check_keys(
                    "v$jj",
                    "|abc\nx\nabcdef\ntail",
                    "|abc\nx\nabcdef\n|tail",
                    Mode::Visual(selection),
                );
            }

            #[test]
            fn entering_visual_after_dollar_preserves_end_of_line() {
                let selection = VisualSelection::at(Utf16Offset(2))
                    .with_cursor(Utf16Offset(12));

                check_keys(
                    "$vjj",
                    "|abc\nx\nabcdef\ntail",
                    "ab|c\nx\nabcdef\n|tail",
                    Mode::Visual(selection),
                );
            }

            #[test]
            fn exiting_visual_after_dollar_resets_end_of_line() {
                check_keys(
                    "v$\x1bjj",
                    "|abc\nx\nabcdef",
                    "abc\nx\nab|cdef",
                    Mode::Normal,
                );
            }

            #[test]
            fn unsupported_command_preserves_the_preferred_column() {
                check_keys(
                    "jGj",
                    "abcd|ef\nxy\nABCDEF",
                    "abcdef\nxy\nABCD|EF",
                    Mode::Normal,
                );
            }

            #[test]
            fn h_resets_the_preferred_column_before_the_next_j() {
                check_keys(
                    "jhj",
                    "abcd|ef\nxy\nABCDEF",
                    "abcdef\nxy\n|ABCDEF",
                    Mode::Normal,
                );
            }

            #[test]
            fn w_resets_the_preferred_column_before_the_next_j() {
                check_keys(
                    "jwj",
                    "a|bcdef\nxy z\nABCDEF",
                    "abcdef\nxy z\nABC|DEF",
                    Mode::Normal,
                );
            }

            #[test]
            fn cj_keeps_the_starting_lines_indent_and_enters_insert() {
                check_keys(
                    "cj",
                    "  o|ne\n    two\nthree",
                    "  |\nthree",
                    Mode::Insert,
                );
            }

            #[test]
            fn dj_deletes_both_lines_and_restores_the_column() {
                check_keys("dj", "o|ne\ntwo\nthree", "t|hree", Mode::Normal);
            }

            #[test]
            fn blocked_dj_on_the_last_line_allows_the_next_motion() {
                check_keys("djl", "abc\nd|ef", "abc\nde|f", Mode::Normal);
            }
        }

        #[test]
        fn cc_requests_deletion_between_the_indent_and_line_ending() {
            let mut session = normal_session();
            let mut field = FakeField::from_marked_text("one\n  t|wo\nthree");

            let prefix = field.type_char(&mut session, 1, 'c');
            assert!(prefix.update.requests.is_empty());

            let command = field.type_char(&mut session, 2, 'c');
            let [snapshot @ PlatformRequest::ReadFieldSnapshot { .. }]: [_; 1] =
                command.update.requests.try_into().unwrap()
            else {
                panic!("expected cc to request a snapshot");
            };
            let update = field.fulfill(&mut session, snapshot);

            assert!(
                matches!(
                    update.requests.as_slice(),
                    [PlatformRequest::DeleteRange {
                        start: Utf16Offset(6),
                        length: 3,
                        ..
                    }]
                ),
                "unexpected cc requests: {:?}",
                update.requests
            );
            assert_eq!(
                field.registers.put_source(RegisterTarget::Default),
                None
            );

            let [deletion] = update.requests.try_into().unwrap();
            let changed = field.fulfill(&mut session, deletion);

            assert_eq!(changed.failure, None);
            assert_eq!(field.marked_text(), "one\n  |\nthree");
            assert_unnamed_register(&field, "  two", RegisterStyle::Linewise);
        }

        #[test]
        fn cc_and_dd_save_an_empty_line_without_requesting_an_edit() {
            // A field snapshot represents an empty field as one blank line.
            for (key, before, mode) in [
                ('c', "one\n|\ntwo", Mode::Insert),
                ('c', "|", Mode::Insert),
                ('d', "|", Mode::Normal),
            ] {
                let mut session = normal_session();
                let mut field = field_with_yank(before, Some("prior"));

                let prefix = field.type_char(&mut session, 1, key);
                assert!(prefix.update.requests.is_empty());
                let command = field.type_char(&mut session, 2, key);
                let [snapshot] = command.update.requests.try_into().unwrap();
                let finished = field.fulfill(&mut session, snapshot);

                assert_eq!(finished.failure, None);
                assert!(finished.requests.is_empty());
                assert_eq!(finished.ui_state.mode, mode);
                assert_eq!(field.marked_text(), before);
                assert_unnamed_register(&field, "", RegisterStyle::Linewise);
            }
        }

        #[test]
        fn cc_on_indentation_only_line_moves_to_end_before_delivering_typing() {
            let mut session = normal_session();
            let mut field = field_with_yank("  |  ", Some("prior"));

            field.type_char(&mut session, 1, 'c');
            let command = field.type_char(&mut session, 2, 'c');
            let [snapshot] = command.update.requests.try_into().unwrap();
            let typing = field.type_char(&mut session, 3, 'X');
            assert_eq!(typing.decision, KeyHandlingDecision::Defer);
            assert!(typing.update.requests.is_empty());

            let planned = field.fulfill(&mut session, snapshot);

            assert_unnamed_register(&field, "    ", RegisterStyle::Linewise);
            assert!(
                matches!(
                    planned.requests.as_slice(),
                    [PlatformRequest::SetSelection {
                        start: Utf16Offset(4),
                        length: 0,
                        ..
                    }]
                ),
                "expected cc to move past the indentation, got {:?}",
                planned.requests
            );
            let [set_selection] = planned.requests.try_into().unwrap();
            let resumed = field.fulfill(&mut session, set_selection);

            assert_eq!(field.marked_text(), "    |");
            assert_eq!(resumed.ui_state.mode, Mode::Insert);
            let [delivery] = resumed.requests.try_into().unwrap();
            assert!(matches!(
                &delivery,
                PlatformRequest::DeliverInputs { input_ids, .. }
                    if input_ids.as_slice() == [InputId(3)]
            ));

            let finished = field.fulfill(&mut session, delivery);
            assert_eq!(field.marked_text(), "    X|");
            assert!(finished.requests.is_empty());
            assert_eq!(finished.failure, None);
        }

        #[test]
        fn counted_line_operator_on_final_line_resumes_queued_normal_motion() {
            for operator in ['c', 'd'] {
                let mut session = normal_session();
                let mut field = FakeField::from_marked_text("one\nt|wo");

                field.type_char(&mut session, 1, '2');
                field.type_char(&mut session, 2, operator);
                let command = field.type_char(&mut session, 3, operator);
                let [snapshot] = command.update.requests.try_into().unwrap();
                field.type_char(&mut session, 4, 'l');

                let resumed = field.fulfill(&mut session, snapshot);

                assert_eq!(resumed.failure, None);
                assert_eq!(resumed.ui_state.mode, Mode::Normal);
                let [
                    discard @ PlatformRequest::DiscardInputs { .. },
                    read @ PlatformRequest::ReadFieldSnapshot { .. },
                ]: [_; 2] = resumed.requests.try_into().unwrap()
                else {
                    panic!("expected the queued l to request a snapshot");
                };
                assert!(field.execute(&mut session, discard).is_none());
                let planned = field.fulfill(&mut session, read);
                let [move_caret] = planned.requests.try_into().unwrap();
                let finished = field.fulfill(&mut session, move_caret);

                assert_eq!(finished.failure, None);
                assert_eq!(field.marked_text(), "one\ntw|o");
            }
        }

        #[test]
        fn counted_deletes_use_the_operator_and_target_counts() {
            for (prefix, target, initial, expected) in [
                (
                    "d2",
                    'd',
                    "|one\ntwo\nthree\nfour\nfive",
                    "|three\nfour\nfive",
                ),
                (
                    "2d",
                    'd',
                    "|one\ntwo\nthree\nfour\nfive",
                    "|three\nfour\nfive",
                ),
                ("2d2", 'd', "|one\ntwo\nthree\nfour\nfive", "|five"),
                ("2d", '0', "one\ntw|o", "one\n|o"),
            ] {
                let mut session = normal_session();
                let mut field = FakeField::from_marked_text(initial);

                for (id, key) in (1..).zip(prefix.chars()) {
                    let response = field.type_char(&mut session, id, key);
                    assert!(response.update.requests.is_empty());
                }

                let command = field.type_char(
                    &mut session,
                    prefix.len() as u64 + 1,
                    target,
                );
                assert_eq!(
                    command.update.ui_state.pending_input, "",
                    "{prefix}{target}"
                );
                let [snapshot] = command.update.requests.try_into().unwrap();
                let planned = field.fulfill(&mut session, snapshot);
                let [deletion] = planned.requests.try_into().unwrap();
                let finished = field.fulfill(&mut session, deletion);

                assert_eq!(finished.failure, None, "{prefix}{target}");
                assert_eq!(field.marked_text(), expected, "{prefix}{target}");
                assert!(
                    finished.requests.is_empty(),
                    "{:?}",
                    finished.requests
                );
            }
        }

        #[test]
        fn dd_deletes_the_middle_line_and_preserves_the_caret_column() {
            let mut session = normal_session();
            let mut field = FakeField::from_marked_text("one\nt|wo\nthree");

            let prefix = field.type_char(&mut session, 1, 'd');
            assert!(prefix.update.requests.is_empty());

            let command = field.type_char(&mut session, 2, 'd');
            let [snapshot @ PlatformRequest::ReadFieldSnapshot { .. }]: [_; 1] =
                command.update.requests.try_into().unwrap()
            else {
                panic!("expected dd to request a snapshot");
            };
            let update = field.fulfill(&mut session, snapshot);

            assert!(
                matches!(
                    update.requests.as_slice(),
                    [PlatformRequest::DeleteRange {
                        start: Utf16Offset(4),
                        length: 4,
                        ..
                    }]
                ),
                "unexpected dd requests: {:?}",
                update.requests
            );

            let [deletion] = update.requests.try_into().unwrap();
            let deleted = field.fulfill(&mut session, deletion);

            assert_eq!(field.marked_text(), "one\n|three");
            assert_eq!(deleted.failure, None);
            assert!(
                matches!(
                    deleted.requests.as_slice(),
                    [PlatformRequest::SetSelection {
                        start: Utf16Offset(5),
                        length: 0,
                        ..
                    }]
                ),
                "expected dd to restore the caret column, got {:?}",
                deleted.requests
            );

            let [set_selection] = deleted.requests.try_into().unwrap();
            let finished = field.fulfill(&mut session, set_selection);

            assert_eq!(field.marked_text(), "one\nt|hree");
            assert_eq!(finished.failure, None);
            assert!(finished.requests.is_empty());
        }

        #[test]
        fn dd_on_the_final_line_restores_the_column_on_the_previous_line() {
            let mut session = normal_session();
            let mut field = FakeField::from_marked_text("one\nt|wo");

            field.type_char(&mut session, 1, 'd');
            let command = field.type_char(&mut session, 2, 'd');
            let [snapshot] = command.update.requests.try_into().unwrap();
            let planned = field.fulfill(&mut session, snapshot);

            let [
                deletion @ PlatformRequest::DeleteRange {
                    start: Utf16Offset(3),
                    length: 4,
                    ..
                },
            ]: [_; 1] = planned.requests.try_into().unwrap()
            else {
                panic!("expected dd to delete the preceding newline and two");
            };
            let deleted = field.fulfill(&mut session, deletion);
            assert_eq!(field.marked_text(), "one|");
            assert_unnamed_register(&field, "two", RegisterStyle::Linewise);

            let [
                set_selection @ PlatformRequest::SetSelection {
                    start: Utf16Offset(1),
                    length: 0,
                    ..
                },
            ]: [_; 1] = deleted.requests.try_into().unwrap()
            else {
                panic!(
                    "expected dd to restore the column on the previous line"
                );
            };
            let finished = field.fulfill(&mut session, set_selection);

            assert_eq!(field.marked_text(), "o|ne");
            assert_eq!(finished.failure, None);
            assert!(finished.requests.is_empty());
        }

        #[test]
        fn motion_deletes_request_the_expected_utf16_range() {
            for (motion_key, initial, start, expected_length, remaining) in [
                ('h', "a👩‍💻|bc", 1, 5, "abc"),
                ('$', "o|n👩‍💻\ntwo", 1, 6, "o\ntwo"),
                ('w', "|one two", 0, 4, "two"),
                ('w', "|one\ntwo", 0, 3, "\ntwo"),
                ('w', "|one  \r\n  two", 0, 5, "\r\n  two"),
                ('w', "|\n  two", 0, 1, "  two"),
                ('b', "one |two", 0, 4, "two"),
                ('w', "|one", 0, 3, ""),
                ('w', "|😀😀", 0, 4, ""),
                ('w', "😀 |two three", 3, 4, "😀 three"),
            ] {
                let mut session = normal_session();
                let mut field = FakeField::from_marked_text(initial);

                press_char(&mut session, 1, 'd');
                let motion = press_char(&mut session, 2, motion_key);
                let snapshot = motion
                    .update
                    .requests
                    .into_iter()
                    .next()
                    .unwrap_or_else(|| {
                        panic!("expected a snapshot request for d{motion_key} on {initial:?}")
                    });
                let update = field.fulfill(&mut session, snapshot);

                assert!(
                    matches!(
                        update.requests.as_slice(),
                        [PlatformRequest::DeleteRange {
                            session_id: FieldSessionId(1),
                            start: Utf16Offset(offset),
                            length,
                            ..
                        }] if *offset == start && *length == expected_length
                    ),
                    "d{motion_key} on {initial:?}: unexpected delete request {:?}",
                    update.requests
                );

                let Some(PendingFieldRequest::Deletion {
                    expected_text,
                    expected_caret,
                    ..
                }) = session.execution.pending_request()
                else {
                    panic!(
                        "expected a pending deletion for d{motion_key} on {initial:?}"
                    );
                };
                assert_eq!(
                    expected_text,
                    &remaining.encode_utf16().collect::<Vec<_>>()
                );
                assert_eq!(*expected_caret, Utf16Offset(start));
            }
        }

        mod characterwise_operators_on_empty_lines {
            use super::*;

            fn check(keys: &str, mode: Mode, expected_register: &str) {
                for before in ["one\n|\ntwo", "one\r\n|\r\ntwo", "|\ntwo"] {
                    let mut session = normal_session();
                    let mut field = field_with_yank(before, Some("prior"));
                    let case = format!("{keys} on {before:?}");

                    for (id, key) in (1..).zip(keys.chars()) {
                        let response = field.type_char(&mut session, id, key);
                        assert_eq!(
                            response.decision,
                            KeyHandlingDecision::Consume,
                            "{case}"
                        );
                        let mut update = response.update;
                        while !update.requests.is_empty() {
                            let [request] =
                                update.requests.try_into().expect(&case);
                            update = field.fulfill(&mut session, request);
                        }
                        assert_eq!(update.failure, None, "{case}");
                    }

                    assert_eq!(field.marked_text(), before, "{case}");
                    assert_eq!(session.ui_state().mode, mode, "{case}");
                    assert_unnamed_register(
                        &field,
                        expected_register,
                        RegisterStyle::Characterwise,
                    );
                }
            }

            #[test]
            fn delete_to_end_preserves_the_newline_and_register() {
                check("d$", Mode::Normal, "prior");
            }

            #[test]
            fn uppercase_d_preserves_the_newline_and_register() {
                check("D", Mode::Normal, "prior");
            }

            #[test]
            fn delete_inner_word_preserves_the_register() {
                check("diw", Mode::Normal, "prior");
            }

            #[test]
            fn change_to_end_saves_an_empty_value() {
                check("c$", Mode::Insert, "");
            }

            #[test]
            fn uppercase_c_saves_an_empty_value() {
                check("C", Mode::Insert, "");
            }

            #[test]
            fn change_inner_word_saves_an_empty_value() {
                check("ciw", Mode::Insert, "");
            }

            #[test]
            fn change_to_line_start_preserves_the_register() {
                check("c0", Mode::Insert, "prior");
            }

            #[test]
            fn change_left_preserves_the_register() {
                check("ch", Mode::Insert, "prior");
            }
        }

        #[test]
        fn operators_respect_line_boundaries_and_counts() {
            for (keys, before, after, mode) in [
                ("C", "on|e\ntwo", "on|\ntwo", Mode::Insert),
                ("D", "on|e\ntwo", "o|n\ntwo", Mode::Normal),
                (
                    "2C",
                    "on|e\ntwo\nthree\nfour",
                    "on|\nthree\nfour",
                    Mode::Insert,
                ),
                (
                    "2D",
                    "on|e\ntwo\nthree\nfour",
                    "o|n\nthree\nfour",
                    Mode::Normal,
                ),
                ("db", "one\n|two", "|two", Mode::Normal),
                ("cb", "  one\r\n|two", "  |\r\ntwo", Mode::Insert),
                ("db", "hello one\n|two", "hello| \ntwo", Mode::Normal),
                ("cb", "hello one\n|two", "hello |\ntwo", Mode::Insert),
                ("cw", "|\n  two", "|\n  two", Mode::Insert),
                ("cw", "one|  \n  two", "one|\n  two", Mode::Insert),
                ("2dw", "|one\ntwo three", "|three", Mode::Normal),
                ("2cw", "|one\ntwo three", "| three", Mode::Insert),
                ("d2w", "|one two\nthree", "|\nthree", Mode::Normal),
            ] {
                let mut session = normal_session();
                let mut field = FakeField::from_marked_text(before);
                let case = format!("{keys} on {before:?}");

                for (id, key) in (1..).zip(keys.chars()) {
                    let response = field.type_char(&mut session, id, key);
                    assert_eq!(
                        response.decision,
                        KeyHandlingDecision::Consume,
                        "{case}"
                    );

                    let mut update = response.update;
                    while !update.requests.is_empty() {
                        assert_eq!(update.failure, None, "{case}");
                        let [request] =
                            update.requests.try_into().expect(&case);
                        update = field.fulfill(&mut session, request);
                    }
                    assert_eq!(update.failure, None, "{case}");
                }

                assert_eq!(field.marked_text(), after, "{case}");
                assert_eq!(session.ui_state().mode, mode, "{case}");
            }
        }

        #[test]
        fn change_word_on_whitespace_preserves_the_next_word() {
            let mut session = normal_session();
            let mut field = FakeField::from_marked_text("one|  two");

            field.type_char(&mut session, 1, 'c');
            let motion = field.type_char(&mut session, 2, 'w');
            let [snapshot]: [_; 1] = motion.update.requests.try_into().unwrap();
            let planned = field.fulfill(&mut session, snapshot);
            let [deletion]: [_; 1] = planned.requests.try_into().unwrap();

            let finished = field.fulfill(&mut session, deletion);

            assert_eq!(field.marked_text(), "one|two");
            assert_eq!(finished.ui_state.mode, Mode::Insert);
            assert_eq!(finished.failure, None);
        }

        #[test]
        fn change_word_delivers_queued_typing_after_verified_deletion() {
            let mut session = normal_session();
            let mut field = FakeField::from_marked_text("on|e two");

            field.type_char(&mut session, 1, 'c');
            let motion = field.type_char(&mut session, 2, 'w');
            let [snapshot]: [_; 1] = motion.update.requests.try_into().unwrap();
            let planned = field.fulfill(&mut session, snapshot);
            let [
                deletion @ PlatformRequest::DeleteRange {
                    start: Utf16Offset(2),
                    length: 1,
                    ..
                },
            ]: [_; 1] = planned.requests.try_into().unwrap()
            else {
                panic!("cw should delete only the e under the cursor");
            };

            let typing = field.type_char(&mut session, 3, 'X');
            assert_eq!(typing.decision, KeyHandlingDecision::Defer);
            assert_eq!(typing.update.ui_state.mode, Mode::Normal);
            assert!(typing.update.requests.is_empty());

            let resumed = field.fulfill(&mut session, deletion);
            assert_eq!(field.marked_text(), "on| two");
            assert_eq!(resumed.ui_state.mode, Mode::Insert);
            let [delivery]: [_; 1] = resumed.requests.try_into().unwrap();
            assert!(matches!(
                &delivery,
                PlatformRequest::DeliverInputs { input_ids, .. }
                    if input_ids.as_slice() == [InputId(3)]
            ));

            let finished = field.fulfill(&mut session, delivery);
            assert_eq!(field.marked_text(), "onX| two");
            assert!(finished.requests.is_empty());
            assert_eq!(finished.failure, None);
        }

        #[test]
        fn later_motion_waits_for_verified_deletion() {
            let mut session = normal_session();
            let mut field = FakeField::from_marked_text("|one two three");
            let deletion =
                queue_motion_behind_deletion(&mut session, &mut field);
            let PlatformRequest::DeleteRange {
                session_id,
                operation_id,
                ..
            } = deletion
            else {
                unreachable!()
            };

            for (target, operation) in [
                (FieldSessionId(session_id.0 + 1), operation_id),
                (session_id, OperationId(operation_id.0 + 1)),
            ] {
                let ignored =
                    field.reply_to_deletion(&mut session, target, operation);
                assert_unchanged_update(&ignored);
                assert_eq!(
                    field.registers.put_source(RegisterTarget::Default),
                    None
                );
            }

            let resumed = field.fulfill(&mut session, deletion);
            assert_eq!(field.marked_text(), "|two three");
            assert_unnamed_register(
                &field,
                "one ",
                RegisterStyle::Characterwise,
            );
            assert_eq!(resumed.failure, None);
            let [
                discard,
                snapshot @ PlatformRequest::ReadFieldSnapshot { .. },
            ]: [_; 2] = resumed.requests.try_into().unwrap()
            else {
                panic!("expected a discard and a fresh snapshot for queued w");
            };

            let duplicate =
                field.reply_to_deletion(&mut session, session_id, operation_id);
            assert_unchanged_update(&duplicate);

            field.execute(&mut session, discard);
            assert!(field.retained.is_empty());
            finish_word_motion(&mut session, &mut field, snapshot);
            assert_eq!(field.marked_text(), "two |three");
        }

        #[test]
        fn unverified_deletion_retires_and_discards_queued_motion() {
            for (observed, failure) in [
                (
                    Ok("|one two three"),
                    FieldSessionFailure::DeletionReadbackMismatch,
                ),
                (
                    Ok("t|wo three"),
                    FieldSessionFailure::DeletionReadbackMismatch,
                ),
                (
                    Ok("|t|wo three"),
                    FieldSessionFailure::DeletionReadbackMismatch,
                ),
                (
                    Err(FieldSnapshotFailure::AcquisitionFailed),
                    FieldSessionFailure::SnapshotAcquisitionFailed,
                ),
                (
                    Err(FieldSnapshotFailure::TargetUnavailable),
                    FieldSessionFailure::FieldTargetUnavailable,
                ),
            ] {
                let mut session = normal_session();
                let mut field = FakeField::from_marked_text("|one two three");
                let PlatformRequest::DeleteRange {
                    session_id,
                    operation_id,
                    ..
                } = queue_motion_behind_deletion(&mut session, &mut field)
                else {
                    unreachable!()
                };
                let observed_field;
                let readback = match observed {
                    Ok(marked) => {
                        observed_field = FakeField::from_marked_text(marked);
                        Ok(observed_field.snapshot())
                    }
                    Err(error) => Err(error),
                };

                field.registers.write(RegisterWrite {
                    target: RegisterTarget::Default,
                    operation: RegisterOperation::Delete,
                    value: RegisterValue {
                        text: "prior".encode_utf16().collect(),
                        style: RegisterStyle::Characterwise,
                    },
                });

                let reply = DeletionReply {
                    session_id,
                    operation_id,
                    readback,
                };
                let update =
                    session.handle_deletion_reply(reply, &mut field.registers);

                assert_eq!(update.failure, Some(failure));
                assert_unnamed_register(
                    &field,
                    "prior",
                    RegisterStyle::Characterwise,
                );
                assert!(session.is_retired());
                assert!(matches!(update.requests.as_slice(),
                    [PlatformRequest::DiscardInputs { input_ids, .. }] if input_ids == &[InputId(3)]
                ));
            }
        }

        mod history_step_reply {
            use super::*;
            use crate::field_session::test_support::prepare_pending_undo;

            fn awaiting_undo() -> (FieldSession, OperationId) {
                let mut session = independent_session(1);
                let operation_id = prepare_pending_undo(&mut session);

                (session, operation_id)
            }

            #[test]
            fn queued_undo_gets_a_fresh_operation_even_with_empty_history() {
                let mut session = normal_session();
                let mut field = FakeField::from_marked_text("a|bc");

                let first = field.type_char(&mut session, 1, 'u');
                let queued = field.type_char(&mut session, 2, 'u');

                assert_eq!(queued.decision, KeyHandlingDecision::Defer);
                assert_unchanged_update(&queued.update);
                let [
                    first_undo @ PlatformRequest::HistoryStep {
                        direction: HistoryDirection::Undo,
                        operation_id: first_id,
                        ..
                    },
                ]: [_; 1] = first.update.requests.try_into().unwrap()
                else {
                    panic!("expected the first undo request");
                };

                let resumed = field.fulfill(&mut session, first_undo);

                let [
                    discard,
                    next_undo @ PlatformRequest::HistoryStep {
                        direction: HistoryDirection::Undo,
                        operation_id: next_id,
                        ..
                    },
                ]: [_; 2] = resumed.requests.try_into().unwrap()
                else {
                    panic!("expected to release the queued key and undo again");
                };
                assert_ne!(first_id, next_id);
                field.execute(&mut session, discard);
                assert!(field.retained.is_empty());

                let finished = field.fulfill(&mut session, next_undo);

                assert_unchanged_update(&finished);
                assert_eq!(field.marked_text(), "a|bc");
                let insert = field.type_char(&mut session, 3, 'i');
                assert_eq!(insert.update.ui_state.mode, Mode::Insert);
            }

            #[test]
            fn undo_reverses_host_typing_one_edit_at_a_time() {
                let mut session = independent_session(1);
                let mut field = FakeField::from_marked_text("a|b");

                let typed = field.type_char(&mut session, 1, 'u');
                field.type_char(&mut session, 2, '😀');

                assert_eq!(typed.decision, KeyHandlingDecision::PassThrough);
                assert_eq!(field.marked_text(), "au😀|b");

                let escape = session.handle_input_key(
                    InputId(3),
                    KeyInput {
                        key: Key::Escape,
                        modifiers: Modifiers::default(),
                    },
                    supported_field_facts(),
                );
                let [snapshot] = escape.update.requests.try_into().unwrap();
                let planned = field.fulfill(&mut session, snapshot);
                let [caret] = planned.requests.try_into().unwrap();
                field.fulfill(&mut session, caret);

                for (id, expected) in [(4, "au|b"), (5, "a|b")] {
                    let command = field.type_char(&mut session, id, 'u');
                    let [undo] = command.update.requests.try_into().unwrap();
                    let update = field.fulfill(&mut session, undo);

                    assert_unchanged_update(&update);
                    assert_eq!(field.marked_text(), expected);
                }
            }

            #[test]
            fn redo_replays_undone_edits_in_order_and_stops_at_the_end() {
                use HistoryDirection::{Redo, Undo};

                let mut session = normal_session();
                let mut field = FakeField::from_marked_text("a|b");
                field.insert_char('😀');
                field.insert_char('x');

                for (direction, expected) in [
                    (Undo, "a😀|b"),
                    (Undo, "a|b"),
                    (Redo, "a😀|b"),
                    (Redo, "a😀x|b"),
                    (Redo, "a😀x|b"),
                    (Undo, "a😀|b"),
                ] {
                    let request = session.request_history_step(direction);
                    let update = field.fulfill(&mut session, request);

                    assert_unchanged_update(&update);
                    assert_eq!(field.marked_text(), expected);
                }
            }

            #[test]
            fn new_edit_after_undo_discards_redo_history() {
                let mut session = normal_session();
                let mut field = FakeField::from_marked_text("a|b");
                field.insert_char('x');
                let undo = session.request_history_step(HistoryDirection::Undo);
                field.fulfill(&mut session, undo);
                assert_eq!(field.marked_text(), "a|b");

                field.insert_char('y');
                let redo = session.request_history_step(HistoryDirection::Redo);
                let update = field.fulfill(&mut session, redo);

                assert_unchanged_update(&update);
                assert_eq!(field.marked_text(), "ay|b");
            }

            #[test]
            fn redo_survives_caret_collapse_after_undoing_a_deletion() {
                let mut session = normal_session();
                let mut field = FakeField::from_marked_text("a|😀b");
                let delete = field.type_char(&mut session, 1, 'x');
                let [snapshot] = delete.update.requests.try_into().unwrap();
                let planned = field.fulfill(&mut session, snapshot);
                let [deletion] = planned.requests.try_into().unwrap();
                field.fulfill(&mut session, deletion);
                assert_eq!(field.marked_text(), "a|b");

                let undo = session.request_history_step(HistoryDirection::Undo);
                let restored = field.fulfill(&mut session, undo);
                assert_eq!(field.marked_text(), "a|😀|b");

                let [caret] = restored.requests.try_into().unwrap();
                field.fulfill(&mut session, caret);
                assert_eq!(field.marked_text(), "a|😀b");

                let redo = session.request_history_step(HistoryDirection::Redo);
                let update = field.fulfill(&mut session, redo);

                assert_unchanged_update(&update);
                assert_eq!(field.marked_text(), "a|b");
            }

            #[test]
            fn restored_selection_collapses_before_queued_motion() {
                let mut session = normal_session();
                let mut field = FakeField::from_marked_text("😀|one two");

                field.type_char(&mut session, 1, '3');
                let delete = field.type_char(&mut session, 2, 'x');
                let [snapshot] = delete.update.requests.try_into().unwrap();
                let planned = field.fulfill(&mut session, snapshot);
                let [deletion] = planned.requests.try_into().unwrap();
                let deleted = field.fulfill(&mut session, deletion);

                assert_unchanged_update(&deleted);
                assert_eq!(field.marked_text(), "😀| two");

                let command = field.type_char(&mut session, 3, 'u');
                let [undo] = command.update.requests.try_into().unwrap();
                let queued = field.type_char(&mut session, 4, 'w');
                let update = field.fulfill(&mut session, undo);

                assert_eq!(queued.decision, KeyHandlingDecision::Defer);
                assert_eq!(field.marked_text(), "😀|one| two");
                assert_eq!(update.failure, None);
                let [
                    caret @ PlatformRequest::SetSelection {
                        start: Utf16Offset(2),
                        length: 0,
                        ..
                    },
                ]: [_; 1] = update.requests.try_into().unwrap()
                else {
                    panic!("expected a caret move to the selection start");
                };

                let resumed = field.fulfill(&mut session, caret);

                assert_eq!(field.marked_text(), "😀|one two");
                assert_eq!(resumed.ui_state.mode, Mode::Normal);
                assert_eq!(resumed.failure, None);
                let [discard, snapshot] = resumed.requests.try_into().unwrap();
                field.execute(&mut session, discard);
                assert!(field.retained.is_empty());

                finish_word_motion(&mut session, &mut field, snapshot);

                assert_eq!(field.marked_text(), "😀one |two");
            }

            #[test]
            fn stale_and_duplicate_replies_leave_pending_work_alone() {
                let (mut session, operation_id) = awaiting_undo();
                let session_id = session.id;
                let mut field = FakeField::from_marked_text("a|bc def");
                field.type_char(&mut session, 2, 'w');

                let reply = |session_id, operation_id| HistoryStepReply {
                    session_id,
                    operation_id,
                    posted: true,
                    readback: Ok(field.snapshot()),
                };

                for stale in [
                    reply(FieldSessionId(session_id.0 + 1), operation_id),
                    reply(session_id, OperationId(operation_id.0 + 1)),
                ] {
                    let ignored = session.handle_history_step_reply(stale);

                    assert_unchanged_update(&ignored);
                }

                let resumed = session
                    .handle_history_step_reply(reply(session_id, operation_id));

                let [discard, snapshot] = resumed.requests.try_into().unwrap();

                let duplicate = session
                    .handle_history_step_reply(reply(session_id, operation_id));

                assert_unchanged_update(&duplicate);

                field.execute(&mut session, discard);
                finish_word_motion(&mut session, &mut field, snapshot);

                assert_eq!(field.marked_text(), "abc |def");
            }

            #[test]
            fn undo_without_caret_work_finishes_in_normal_mode() {
                let caret = FakeField::from_marked_text("a|bc");
                let selection = FakeField::from_marked_text("a|b|c");

                for (posted, readback) in [
                    (true, Ok(caret.snapshot())),
                    (false, Ok(selection.snapshot())),
                    (true, Err(FieldSnapshotFailure::AcquisitionFailed)),
                    (false, Err(FieldSnapshotFailure::AcquisitionFailed)),
                ] {
                    let (mut session, operation_id) = awaiting_undo();

                    let update =
                        session.handle_history_step_reply(HistoryStepReply {
                            session_id: session.id,
                            operation_id,
                            posted,
                            readback,
                        });

                    assert_unchanged_update(&update);
                    assert!(matches!(
                        session.execution,
                        FieldExecutionState::Idle
                    ));
                }
            }

            #[test]
            fn target_loss_before_or_after_posting_discards_queued_input() {
                for posted in [false, true] {
                    let (mut session, operation_id) = awaiting_undo();
                    let queued = press_char(&mut session, 2, 'w');
                    assert_eq!(queued.decision, KeyHandlingDecision::Defer);

                    let update =
                        session.handle_history_step_reply(HistoryStepReply {
                            session_id: session.id,
                            operation_id,
                            posted,
                            readback: Err(
                                FieldSnapshotFailure::TargetUnavailable,
                            ),
                        });

                    assert!(session.is_retired());
                    assert_eq!(
                        update.failure,
                        Some(FieldSessionFailure::FieldTargetUnavailable)
                    );
                    assert_only_discard(&update, InputId(2));
                }
            }
        }

        #[test]
        fn counted_motions_request_a_snapshot_then_move_the_caret() {
            for (key, initial, expected_offset, expected_text) in [
                ('h', "a👩‍💻b|c", 1, "a|👩‍💻bc"),
                ('$', "o|ne\ntwo\nthree", 6, "one\ntw|o\nthree"),
                ('w', "|one two three four", 8, "one two |three four"),
                ('b', "one two three |four", 4, "one |two three four"),
                ('e', "|one two three four", 6, "one tw|o three four"),
            ] {
                let mut session = normal_session();
                let mut field = FakeField::from_marked_text(initial);

                let prefix = session.handle_input_key(
                    InputId(1),
                    char_input('2'),
                    supported_field_facts(),
                );

                assert_eq!(prefix.decision, KeyHandlingDecision::Consume);
                assert_eq!(prefix.update.ui_state.pending_input, "2");
                assert!(prefix.update.requests.is_empty());

                let motion = session.handle_input_key(
                    InputId(2),
                    KeyInput {
                        key: Key::Character(key),
                        modifiers: Modifiers {
                            shift: key == '$',
                            ..Modifiers::default()
                        },
                    },
                    supported_field_facts(),
                );

                assert_eq!(motion.decision, KeyHandlingDecision::Consume);
                assert!(motion.update.ui_state.pending_input.is_empty());
                assert!(
                    matches!(
                        motion.update.requests.as_slice(),
                        [PlatformRequest::ReadFieldSnapshot { .. }]
                    ),
                    "expected 2{key} to request a snapshot, but got {:?}",
                    motion.update.requests
                );

                let snapshot =
                    motion.update.requests.into_iter().next().unwrap();
                let update = field.fulfill(&mut session, snapshot);

                assert!(
                    matches!(
                        update.requests.as_slice(),
                        [PlatformRequest::SetSelection {
                            start: Utf16Offset(position),
                            length: 0,
                            ..
                        }] if *position == expected_offset
                    ),
                    "expected 2{key} to set the caret at {expected_offset}, but got {:?}",
                    update.requests
                );

                let set_selection = update.requests.into_iter().next().unwrap();
                let completion = field.fulfill(&mut session, set_selection);

                assert_eq!(field.marked_text(), expected_text);
                assert_unchanged_update(&completion);
            }
        }

        #[test]
        fn verifies_counted_unicode_finds_in_both_directions_with_fake_adapter()
        {
            // UTF-16 offsets: emoji 0..2, e at 3, e+accent at 5..7, e at 8.
            for (command, initial) in
                [('f', "|😀 e e\u{301} e"), ('F', "😀 e e\u{301} e|")]
            {
                let mut session = normal_session();
                let mut field = FakeField::from_marked_text(initial);
                for (id, character, display) in [
                    (1, '2', "2".to_string()),
                    (2, command, format!("2{command}")),
                ] {
                    let response = session.handle_input_key(
                        InputId(id),
                        char_input(character),
                        supported_field_facts(),
                    );
                    assert_eq!(response.decision, KeyHandlingDecision::Consume);
                    assert_eq!(response.update.failure, None);
                    assert!(response.update.requests.is_empty());
                    assert_eq!(response.update.ui_state.pending_input, display);
                }
                let response = session.handle_input_key(
                    InputId(3),
                    char_input('e'),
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
                assert_eq!(field.marked_text(), initial);
                // Independently expected position, not computed by the planner.
                assert!(matches!(
                    update.requests.as_slice(),
                    [PlatformRequest::SetSelection {
                        session_id: FieldSessionId(1),
                        operation_id: OperationId(1),
                        start: Utf16Offset(5),
                        length: 0,
                    }]
                ));
                assert!(matches!(
                    session.execution.pending_request(),
                    Some(PendingFieldRequest::SelectionChange { .. })
                ));
                let update = field.fulfill(
                    &mut session,
                    update.requests.into_iter().next().unwrap(),
                );
                assert_eq!(field.marked_text(), "😀 e |e\u{301} e");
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
                let mut registers = Registers::new(session.config.clone());
                begin_find(&mut session, 1);

                let reply = FieldSnapshotReply {
                    session_id,
                    operation_id,
                    // If incorrectly accepted, this retires the session.
                    result: Err(FieldSnapshotFailure::TargetUnavailable),
                };
                let update =
                    session.handle_snapshot_reply(reply, &mut registers);

                assert_unchanged_update(&update);
                assert!(!session.is_retired());
                assert!(matches!(
                    session.execution.pending_request(),
                    Some(PendingFieldRequest::Snapshot {
                        operation_id: OperationId(0),
                        purpose: FieldOperationPurpose::ExecuteCommand(
                            VimCommand::Move(VimMotion::FindCharacter {
                                count: 1,
                                landing: FindLanding::OnTarget,
                                target: 'e',
                                ..
                            })
                        ),
                    })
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
                let mut registers = Registers::new(session.config.clone());
                begin_find(&mut session, 1);
                let text: Vec<u16> = "hello".encode_utf16().collect();
                let reply = FieldSnapshotReply {
                    session_id: FieldSessionId(1),
                    operation_id: OperationId(0),
                    result: Ok(FieldSnapshot::new(&text, 0, 0).unwrap()),
                };
                session.handle_snapshot_reply(reply, &mut registers);
                let update = session.handle_selection_change_reply(
                    SelectionChangeReply {
                        session_id,
                        operation_id,
                        outcome: SelectionChangeOutcome::RefusedBeforeChange,
                    },
                );
                assert_unchanged_update(&update);
                assert!(matches!(
                    session.execution.pending_request(),
                    Some(PendingFieldRequest::SelectionChange {
                        operation_id: OperationId(1),
                        expected_start: Utf16Offset(1),
                        expected_length: 0,
                        planning_text,
                        mode_after_selection: Mode::Normal,
                    }) if planning_text == &text
                ));
            }
        }

        #[test]
        fn duplicate_success_replies_cannot_repeat_or_complete_new_work() {
            let mut session = normal_session();
            let mut registers = Registers::new(session.config.clone());
            begin_find(&mut session, 1);
            let text: Vec<u16> = "hello".encode_utf16().collect();
            let snapshot_reply = || FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Ok(FieldSnapshot::new(&text, 0, 0).unwrap()),
            };
            let caret_reply = || SelectionChangeReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(1),
                outcome: SelectionChangeOutcome::Finished {
                    readback: Ok(FieldSnapshot::new(&text, 1, 0).unwrap()),
                },
            };
            session.handle_snapshot_reply(snapshot_reply(), &mut registers);
            assert_unchanged_update(
                &session
                    .handle_snapshot_reply(snapshot_reply(), &mut registers),
            );
            assert!(matches!(
                session.execution.pending_request(),
                Some(PendingFieldRequest::SelectionChange {
                    operation_id: OperationId(1),
                    ..
                })
            ));
            session.handle_selection_change_reply(caret_reply());
            assert_unchanged_update(
                &session.handle_selection_change_reply(caret_reply()),
            );
            assert!(matches!(session.execution, FieldExecutionState::Idle));

            begin_find(&mut session, 3);
            assert_unchanged_update(
                &session
                    .handle_snapshot_reply(snapshot_reply(), &mut registers),
            );
            assert!(matches!(
                session.execution.pending_request(),
                Some(PendingFieldRequest::Snapshot {
                    operation_id: OperationId(2),
                    ..
                })
            ));
            let reply = FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(2),
                result: Ok(FieldSnapshot::new(&text, 0, 0).unwrap()),
            };
            session.handle_snapshot_reply(reply, &mut registers);
            assert_unchanged_update(
                &session.handle_selection_change_reply(caret_reply()),
            );
            assert!(matches!(
                session.execution.pending_request(),
                Some(PendingFieldRequest::SelectionChange {
                    operation_id: OperationId(3),
                    ..
                })
            ));
        }

        #[test]
        fn retirement_clears_pending_find_and_passes_escape_through() {
            let mut session = normal_session();
            let prefix = session.handle_input_key(
                InputId(1),
                char_input('f'),
                supported_field_facts(),
            );

            assert_eq!(prefix.update.ui_state.pending_input, "f");

            session.retire();

            let state = session.ui_state();
            assert_eq!(state.mode, Mode::Insert);
            assert!(state.pending_input.is_empty());

            let escape = session.handle_input_key(
                InputId(2),
                KeyInput {
                    key: Key::Escape,
                    modifiers: Modifiers::default(),
                },
                supported_field_facts(),
            );

            assert_eq!(escape.decision, KeyHandlingDecision::PassThrough);
            assert!(escape.update.requests.is_empty());
            assert_eq!(escape.update.failure, None);
        }

        #[test]
        fn dispatched_caret_move_finishes_on_original_field_after_retirement() {
            let mut session_a = normal_session();
            let mut field_a = FakeField::from_marked_text("|one two");
            let motion = session_a.handle_input_key(
                InputId(1),
                char_input('w'),
                supported_field_facts(),
            );
            let snapshot = motion.update.requests.into_iter().next().unwrap();
            let update = field_a.fulfill(&mut session_a, snapshot);
            let caret_request = update.requests.into_iter().next().unwrap();

            assert!(matches!(
                caret_request,
                PlatformRequest::SetSelection {
                    start: Utf16Offset(4),
                    length: 0,
                    ..
                }
            ));
            assert_eq!(field_a.marked_text(), "|one two");

            session_a.retire();
            let session_b = independent_session(2);
            let field_b = FakeField::from_marked_text("|another field");

            // The adapter completes the request using the field and session
            // captured at dispatch, even though B now has focus.
            let completion = field_a.fulfill(&mut session_a, caret_request);

            assert_eq!(field_a.marked_text(), "one |two");
            assert_eq!(field_b.marked_text(), "|another field");
            assert_eq!(session_b.ui_state().mode, Mode::Insert);
            assert!(completion.requests.is_empty());
            assert_eq!(completion.failure, None);
            assert!(session_a.is_retired());

            let reopened_a = independent_session(3);

            assert_eq!(reopened_a.ui_state().mode, Mode::Insert);
            assert!(!reopened_a.is_retired());
        }

        #[test]
        fn explicit_retirement_discards_queued_input_exactly_once() {
            let mut session = normal_session();
            begin_find(&mut session, 1);
            let queued = press_char(&mut session, 3, 'w');
            assert_eq!(queued.decision, KeyHandlingDecision::Defer);

            let retired = session.retire();
            assert!(
                session.queued_inputs.is_empty(),
                "explicit retirement must drain the queued key"
            );
            assert_only_discard(&retired, InputId(3));
            assert_eq!(retired.ui_state.mode, Mode::Insert);
            assert_eq!(retired.failure, None);

            let repeated = session.retire();
            assert!(
                repeated.requests.is_empty(),
                "input 3 was already released"
            );
            let fresh = press_char(&mut session, 4, 'w');
            assert_eq!(fresh.decision, KeyHandlingDecision::PassThrough);
        }

        #[test]
        fn invalid_planning_context_reports_retirement_cleanup() {
            let text: Vec<u16> = "e\u{301} hello".encode_utf16().collect();
            // A selection fails before planning; a caret inside é fails during planning.
            for (start, length) in [(0, 2), (1, 0)] {
                let mut session = normal_session();
                let mut registers = Registers::new(session.config.clone());
                begin_find(&mut session, 1);
                let queued = press_char(&mut session, 3, 'w');
                assert_eq!(queued.decision, KeyHandlingDecision::Defer);

                let reply = FieldSnapshotReply {
                    session_id: FieldSessionId(1),
                    operation_id: OperationId(0),
                    result: Ok(
                        FieldSnapshot::new(&text, start, length).unwrap()
                    ),
                };
                let retired =
                    session.handle_snapshot_reply(reply, &mut registers);

                assert_eq!(
                    retired.failure,
                    Some(FieldSessionFailure::InvalidPlanningContext)
                );
                assert_only_discard(&retired, InputId(3));
                assert!(session.is_retired());
            }
        }

        #[test]
        fn invalidated_session_ignores_matching_snapshot_reply() {
            let mut session = normal_session();
            let mut registers = Registers::new(session.config.clone());
            begin_find(&mut session, 1);
            session.retire();

            assert!(matches!(session.execution, FieldExecutionState::Idle));

            let text: Vec<u16> = "hello".encode_utf16().collect();
            let reply = FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Ok(FieldSnapshot::new(&text, 0, 0).unwrap()),
            };
            let update = session.handle_snapshot_reply(reply, &mut registers);

            assert!(update.requests.is_empty());
            assert_eq!(update.failure, None);
            assert_eq!(update.ui_state.mode, Mode::Insert);
            assert_eq!(update.ui_state.pending_input, "");
            assert!(session.is_retired());
            assert!(matches!(session.execution, FieldExecutionState::Idle));
        }

        #[test]
        fn insufficient_matches_finish_normally_and_next_find_uses_fresh_snapshot()
         {
            let mut session = normal_session();
            let mut registers = Registers::new(session.config.clone());
            session.handle_input_key(
                InputId(1),
                char_input('2'),
                supported_field_facts(),
            );

            begin_find(&mut session, 2);
            let text: Vec<u16> = "hello".encode_utf16().collect();
            let reply = FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Ok(FieldSnapshot::new(&text, 0, 0).unwrap()),
            };
            let update = session.handle_snapshot_reply(reply, &mut registers);

            assert_unchanged_update(&update);
            assert!(matches!(session.execution, FieldExecutionState::Idle));
            assert!(!session.is_retired());

            session.handle_input_key(
                InputId(4),
                char_input('f'),
                supported_field_facts(),
            );

            let response = session.handle_input_key(
                InputId(5),
                char_input('e'),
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
                session.execution.pending_request(),
                Some(PendingFieldRequest::Snapshot {
                    purpose: FieldOperationPurpose::ExecuteCommand(
                        VimCommand::Move(VimMotion::FindCharacter {
                            count: 1,
                            landing: FindLanding::OnTarget,
                            ..
                        })
                    ),
                    ..
                })
            ));
        }

        #[test]
        fn canceled_and_unsupported_prefixes_do_not_request_snapshots() {
            for cancel in [Key::Escape, Key::Character('é')] {
                let mut session = normal_session();

                session.handle_input_key(
                    InputId(1),
                    char_input('3'),
                    supported_field_facts(),
                );
                session.handle_input_key(
                    InputId(2),
                    char_input('f'),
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
                    session.execution.pending_request(),
                    Some(PendingFieldRequest::Snapshot {
                        operation_id: OperationId(0),
                        purpose: FieldOperationPurpose::ExecuteCommand(
                            VimCommand::Move(VimMotion::FindCharacter {
                                count: 1,
                                landing: FindLanding::OnTarget,
                                ..
                            })
                        ),
                    })
                ));
            }
        }
    }

    mod handle_selection_change_reply {
        use super::super::test_support::{FakeField, press_char};
        use super::*;
        use crate::field_snapshot::FieldSnapshot;

        #[test]
        fn enters_visual_only_after_verifying_the_selection() {
            let mut session = independent_session(1);
            session.mode = Mode::Normal;
            let mut field = FakeField::from_marked_text("a|😀b");
            let visual = Mode::Visual(VisualSelection::at(Utf16Offset(1)));

            let request = session.request_selection_change(
                visual,
                Utf16Offset(1),
                2,
                &field.text,
            );

            assert_eq!(session.ui_state().mode, Mode::Normal);
            assert_eq!(field.marked_text(), "a|😀b");
            assert!(session.execution.pending_request().is_some());

            let update = field.fulfill(&mut session, request);

            assert_eq!(field.marked_text(), "a|😀|b");
            assert_eq!(update.ui_state.mode, visual);
            assert_eq!(update.failure, None);
            assert!(update.requests.is_empty());
            assert!(matches!(session.execution, FieldExecutionState::Idle));
        }

        #[test]
        fn rejects_a_different_range_even_when_text_is_unchanged() {
            let text: Vec<_> = "ab😀c".encode_utf16().collect();
            let origin = Utf16Offset(2);

            for (start, length) in [(2, 0), (2, 3), (0, 2)] {
                let mut session = independent_session(1);
                session.mode = Mode::Normal;

                let PlatformRequest::SetSelection {
                    session_id,
                    operation_id,
                    ..
                } = session.request_selection_change(
                    Mode::Visual(VisualSelection::at(origin)),
                    origin,
                    2,
                    &text,
                )
                else {
                    panic!("expected a selection request");
                };

                let observed =
                    FieldSnapshot::new(&text, start, length).unwrap();
                let update = session.handle_selection_change_reply(
                    SelectionChangeReply {
                        session_id,
                        operation_id,
                        outcome: SelectionChangeOutcome::Finished {
                            readback: Ok(observed),
                        },
                    },
                );

                assert_eq!(
                    update.failure,
                    Some(FieldSessionFailure::SelectionReadbackMismatch)
                );
                assert_eq!(update.ui_state.mode, Mode::Insert);
                assert!(session.is_retired());
            }
        }

        #[test]
        fn retires_when_selection_readback_is_unavailable() {
            let (mut session, mut registers) =
                independent_session_with_registers();
            session.mode = Mode::Normal;
            session.handle_input_key(
                InputId(1),
                char_input('f'),
                supported_field_facts(),
            );
            session.handle_input_key(
                InputId(2),
                char_input('e'),
                supported_field_facts(),
            );

            let text: Vec<u16> = "hello".encode_utf16().collect();
            let reply = FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Ok(FieldSnapshot::new(&text, 0, 0).unwrap()),
            };
            session.handle_snapshot_reply(reply, &mut registers);

            let queued = session.handle_input_key(
                InputId(3),
                char_input('w'),
                supported_field_facts(),
            );
            assert_eq!(queued.decision, KeyHandlingDecision::Defer);

            let update =
                session.handle_selection_change_reply(SelectionChangeReply {
                    session_id: FieldSessionId(1),
                    operation_id: OperationId(1),
                    outcome: SelectionChangeOutcome::Finished {
                        readback: Err(FieldSnapshotFailure::AcquisitionFailed),
                    },
                });

            assert_eq!(
                update.failure,
                Some(FieldSessionFailure::SelectionReadbackUnavailable)
            );
            assert_eq!(update.ui_state.notice, None);
            assert_only_discard(&update, InputId(3));
            assert_eq!(update.ui_state.mode, Mode::Insert);
            assert_eq!(update.ui_state.pending_input, "");
            assert!(session.is_retired());
        }

        #[test]
        fn retires_on_selection_readback_mismatch() {
            let cases = [
                ("changed text", "hallo", 1, 0),
                ("wrong caret", "hello", 0, 0),
                ("nonempty selection", "hello", 1, 1),
            ];

            for (name, observed_text, start, length) in cases {
                let (mut session, mut registers) =
                    independent_session_with_registers();
                session.mode = Mode::Normal;
                session.handle_input_key(
                    InputId(1),
                    char_input('f'),
                    supported_field_facts(),
                );
                session.handle_input_key(
                    InputId(2),
                    char_input('e'),
                    supported_field_facts(),
                );

                let planning_text: Vec<u16> = "hello".encode_utf16().collect();

                let reply = FieldSnapshotReply {
                    session_id: FieldSessionId(1),
                    operation_id: OperationId(0),
                    result: Ok(
                        FieldSnapshot::new(&planning_text, 0, 0).unwrap()
                    ),
                };
                session.handle_snapshot_reply(reply, &mut registers);

                let queued = session.handle_input_key(
                    InputId(3),
                    char_input('w'),
                    supported_field_facts(),
                );
                assert_eq!(queued.decision, KeyHandlingDecision::Defer);

                let readback_text: Vec<u16> =
                    observed_text.encode_utf16().collect();
                let update = session.handle_selection_change_reply(
                    SelectionChangeReply {
                        session_id: FieldSessionId(1),
                        operation_id: OperationId(1),
                        outcome: SelectionChangeOutcome::Finished {
                            readback: Ok(FieldSnapshot::new(
                                &readback_text,
                                start,
                                length,
                            )
                            .unwrap()),
                        },
                    },
                );

                assert_eq!(
                    update.failure,
                    Some(FieldSessionFailure::SelectionReadbackMismatch),
                    "case: {name}",
                );
                assert_eq!(
                    update.ui_state.notice,
                    Some(UserFacingNotice::Error(
                        UserFacingError::SelectionReadbackMismatch
                    ))
                );
                assert_eq!(session.ui_state(), update.ui_state);

                assert_only_discard(&update, InputId(3));
                assert_eq!(
                    update.ui_state.mode,
                    Mode::Insert,
                    "case:
  {name}"
                );
                assert!(session.is_retired(), "case: {name}");

                let next = press_char(&mut session, 4, 'a');
                assert_eq!(next.decision, KeyHandlingDecision::PassThrough);
                assert_eq!(next.update.ui_state.notice, None);
            }
        }

        #[test]
        fn ignores_matching_caret_completion_after_retirement() {
            let (mut session, mut registers) =
                independent_session_with_registers();
            session.mode = Mode::Normal;
            session.handle_input_key(
                InputId(1),
                char_input('f'),
                supported_field_facts(),
            );
            session.handle_input_key(
                InputId(2),
                char_input('e'),
                supported_field_facts(),
            );

            let text: Vec<u16> = "hello".encode_utf16().collect();
            let reply = FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Ok(FieldSnapshot::new(&text, 0, 0).unwrap()),
            };
            session.handle_snapshot_reply(reply, &mut registers);
            assert!(matches!(
                session.execution.pending_request(),
                Some(PendingFieldRequest::SelectionChange {
                    operation_id: OperationId(1),
                    ..
                })
            ));

            session.retire();

            // Correct IDs and readback would complete an active session's
            // operation, so only retirement should prevent acceptance here.
            let update =
                session.handle_selection_change_reply(SelectionChangeReply {
                    session_id: FieldSessionId(1),
                    operation_id: OperationId(1),
                    outcome: SelectionChangeOutcome::Finished {
                        readback: Ok(FieldSnapshot::new(&text, 1, 0).unwrap()),
                    },
                });

            assert!(update.requests.is_empty());
            assert_eq!(update.failure, None);
            assert_eq!(update.ui_state.mode, Mode::Insert);
            assert_eq!(update.ui_state.pending_input, "");
            assert!(session.is_retired());
            assert!(matches!(&session.execution, FieldExecutionState::Idle));
        }

        #[test]
        fn unresolved_preserves_selection_change_until_verified_completion() {
            let (mut session, mut registers) =
                independent_session_with_registers();
            session.mode = Mode::Normal;
            session.handle_input_key(
                InputId(1),
                char_input('f'),
                supported_field_facts(),
            );
            session.handle_input_key(
                InputId(2),
                char_input('e'),
                supported_field_facts(),
            );

            let text: Vec<u16> = "hello".encode_utf16().collect();
            let reply = FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Ok(FieldSnapshot::new(&text, 0, 0).unwrap()),
            };
            session.handle_snapshot_reply(reply, &mut registers);

            let update =
                session.handle_selection_change_reply(SelectionChangeReply {
                    session_id: FieldSessionId(1),
                    operation_id: OperationId(1),
                    outcome: SelectionChangeOutcome::Unresolved,
                });

            assert!(update.requests.is_empty());
            assert_eq!(update.ui_state.mode, Mode::Normal);
            assert_eq!(update.ui_state.pending_input, "");
            assert!(matches!(
                session.execution.pending_request(),
                Some(PendingFieldRequest::SelectionChange {
                    operation_id: OperationId(1),
                    expected_start: Utf16Offset(1),
                    expected_length: 0,
                    planning_text,
                    mode_after_selection: Mode::Normal,
                }) if planning_text == &text
            ));

            let update =
                session.handle_selection_change_reply(SelectionChangeReply {
                    session_id: FieldSessionId(1),
                    operation_id: OperationId(1),
                    outcome: SelectionChangeOutcome::Finished {
                        readback: Ok(FieldSnapshot::new(&text, 1, 0).unwrap()),
                    },
                });

            assert!(update.requests.is_empty());
            assert_eq!(update.ui_state.mode, Mode::Normal);
            assert_eq!(update.ui_state.pending_input, "");
            assert!(matches!(session.execution, FieldExecutionState::Idle));
        }

        #[test]
        fn accepts_verified_selection_change() {
            let (mut session, mut registers) =
                independent_session_with_registers();
            session.mode = Mode::Normal;

            session.handle_input_key(
                InputId(1),
                char_input('f'),
                supported_field_facts(),
            );
            session.handle_input_key(
                InputId(2),
                char_input('e'),
                supported_field_facts(),
            );

            let text: Vec<u16> = "hello".encode_utf16().collect();
            let reply = FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Ok(FieldSnapshot::new(&text, 0, 0).unwrap()),
            };
            session.handle_snapshot_reply(reply, &mut registers);

            assert!(matches!(
                session.execution.pending_request(),
                Some(PendingFieldRequest::SelectionChange {
                    operation_id: OperationId(1),
                    ..
                })
            ));

            let update =
                session.handle_selection_change_reply(SelectionChangeReply {
                    session_id: FieldSessionId(1),
                    operation_id: OperationId(1),
                    outcome: SelectionChangeOutcome::Finished {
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
            let (mut session, mut registers) =
                independent_session_with_registers();
            session.mode = Mode::Normal;

            session.handle_input_key(
                InputId(1),
                char_input('f'),
                supported_field_facts(),
            );
            session.handle_input_key(
                InputId(2),
                char_input('e'),
                supported_field_facts(),
            );

            let text: Vec<u16> = "hello".encode_utf16().collect();
            let reply = FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Ok(FieldSnapshot::new(&text, 0, 0).unwrap()),
            };
            session.handle_snapshot_reply(reply, &mut registers);

            let update =
                session.handle_selection_change_reply(SelectionChangeReply {
                    session_id: FieldSessionId(1),
                    operation_id: OperationId(1),
                    outcome: SelectionChangeOutcome::RefusedBeforeChange,
                });

            assert_eq!(
                update.failure,
                Some(FieldSessionFailure::SelectionChangeRefused)
            );
            assert!(update.requests.is_empty());
            assert_eq!(update.ui_state.mode, Mode::Normal);
            assert_eq!(update.ui_state.pending_input, "");
            assert!(matches!(session.execution, FieldExecutionState::Idle));

            let duplicate =
                session.handle_selection_change_reply(SelectionChangeReply {
                    session_id: FieldSessionId(1),
                    operation_id: OperationId(1),
                    outcome: SelectionChangeOutcome::RefusedBeforeChange,
                });

            assert_eq!(duplicate.failure, None);
            assert!(duplicate.requests.is_empty());
            assert!(matches!(session.execution, FieldExecutionState::Idle));
        }
    }

    mod handle_snapshot_reply {
        use super::*;
        use crate::{
            field_session::protocol::FieldSnapshotFailure,
            field_snapshot::FieldSnapshot, motion::FindDirection,
            pending_command::VimMotion,
        };

        #[test]
        fn finishes_without_movement_when_find_has_no_match() {
            let (mut session, mut registers) =
                independent_session_with_registers();
            session.mode = Mode::Normal;
            session.handle_input_key(
                InputId(1),
                char_input('f'),
                supported_field_facts(),
            );
            session.handle_input_key(
                InputId(2),
                char_input('z'),
                supported_field_facts(),
            );

            let text: Vec<u16> = "hello".encode_utf16().collect();
            let reply = FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Ok(FieldSnapshot::new(&text, 0, 0).unwrap()),
            };
            let update = session.handle_snapshot_reply(reply, &mut registers);

            assert!(update.requests.is_empty());
            assert_eq!(update.failure, None);
            assert_eq!(update.ui_state.pending_input, "");
            assert_eq!(update.ui_state.mode, Mode::Normal);
            assert!(matches!(session.execution, FieldExecutionState::Idle));
            assert!(!session.is_retired());
        }

        #[test]
        fn retires_on_nonempty_selection_before_planning() {
            let (mut session, mut registers) =
                independent_session_with_registers();
            session.mode = Mode::Normal;
            session.handle_input_key(
                InputId(1),
                char_input('f'),
                supported_field_facts(),
            );
            session.handle_input_key(
                InputId(2),
                char_input('e'),
                supported_field_facts(),
            );

            let text: Vec<u16> = "hello".encode_utf16().collect();
            let reply = FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Ok(FieldSnapshot::new(&text, 0, 2).unwrap()),
            };
            let update = session.handle_snapshot_reply(reply, &mut registers);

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
            let (mut session, mut registers) =
                independent_session_with_registers();
            session.mode = Mode::Normal;
            session.handle_input_key(
                InputId(1),
                char_input('f'),
                supported_field_facts(),
            );
            session.handle_input_key(
                InputId(2),
                char_input('e'),
                supported_field_facts(),
            );

            let text: Vec<u16> = "e\u{301} hello".encode_utf16().collect();
            let reply = FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Ok(FieldSnapshot::new(&text, 1, 0).unwrap()),
            };
            let update = session.handle_snapshot_reply(reply, &mut registers);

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
            let (mut session, mut registers) =
                independent_session_with_registers();
            session.mode = Mode::Normal;
            session.handle_input_key(
                InputId(1),
                char_input('f'),
                supported_field_facts(),
            );
            session.handle_input_key(
                InputId(2),
                char_input('e'),
                supported_field_facts(),
            );

            let reply = FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Err(FieldSnapshotFailure::TargetUnavailable),
            };
            let update = session.handle_snapshot_reply(reply, &mut registers);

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
                char_input('f'),
                supported_field_facts(),
            );

            assert_eq!(result.decision, KeyHandlingDecision::PassThrough);
            assert!(result.update.requests.is_empty());
            assert_eq!(result.update.ui_state.pending_input, "");
        }

        #[test]
        fn reports_snapshot_acquisition_failure_and_ignores_duplicate() {
            let (mut session, mut registers) =
                independent_session_with_registers();
            session.mode = Mode::Normal;
            session.handle_input_key(
                InputId(1),
                char_input('f'),
                supported_field_facts(),
            );
            session.handle_input_key(
                InputId(2),
                char_input('e'),
                supported_field_facts(),
            );

            let reply = FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Err(FieldSnapshotFailure::AcquisitionFailed),
            };
            let update = session.handle_snapshot_reply(reply, &mut registers);

            assert_eq!(
                update.failure,
                Some(FieldSessionFailure::SnapshotAcquisitionFailed)
            );
            assert!(update.requests.is_empty());
            assert_eq!(update.ui_state.mode, Mode::Normal);
            assert_eq!(update.ui_state.pending_input, "");
            assert!(matches!(session.execution, FieldExecutionState::Idle));

            let reply = FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Err(FieldSnapshotFailure::AcquisitionFailed),
            };
            let duplicate =
                session.handle_snapshot_reply(reply, &mut registers);

            assert_eq!(duplicate.failure, None);
            assert!(duplicate.requests.is_empty());
            assert!(matches!(session.execution, FieldExecutionState::Idle));
        }

        #[test]
        fn ignores_wrong_kind_replies_with_matching_ids() {
            let (mut session, mut registers) =
                independent_session_with_registers();
            session.mode = Mode::Normal;
            session.handle_input_key(
                InputId(1),
                char_input('f'),
                supported_field_facts(),
            );
            session.handle_input_key(
                InputId(2),
                char_input('e'),
                supported_field_facts(),
            );

            let update =
                session.handle_selection_change_reply(SelectionChangeReply {
                    session_id: FieldSessionId(1),
                    operation_id: OperationId(0),
                    outcome: SelectionChangeOutcome::RefusedBeforeChange,
                });
            assert!(update.requests.is_empty());
            assert!(matches!(
                session.execution.pending_request(),
                Some(PendingFieldRequest::Snapshot {
                    operation_id: OperationId(0),
                    ..
                })
            ));

            let text: Vec<u16> = "hello".encode_utf16().collect();
            let reply = FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Ok(FieldSnapshot::new(&text, 0, 0).unwrap()),
            };
            session.handle_snapshot_reply(reply, &mut registers);
            let reply = FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(1),
                result: Ok(FieldSnapshot::new(&text, 0, 0).unwrap()),
            };
            let update = session.handle_snapshot_reply(reply, &mut registers);
            assert!(update.requests.is_empty());
            assert!(matches!(
                session.execution.pending_request(),
                Some(PendingFieldRequest::SelectionChange {
                    operation_id: OperationId(1),
                    expected_start: Utf16Offset(1),
                    expected_length: 0,
                    planning_text,
                    mode_after_selection: Mode::Normal,
                }) if planning_text == &text
            ));
        }

        #[test]
        fn requests_selection_change_for_matching_snapshot() {
            let (mut session, mut registers) =
                independent_session_with_registers();
            session.mode = Mode::Normal;

            session.handle_input_key(
                InputId(1),
                char_input('f'),
                supported_field_facts(),
            );
            session.handle_input_key(
                InputId(2),
                char_input('e'),
                supported_field_facts(),
            );

            let text: Vec<u16> = "hello".encode_utf16().collect();
            let snapshot = FieldSnapshot::new(&text, 0, 0).unwrap();
            let reply = FieldSnapshotReply {
                session_id: session.id,
                operation_id: OperationId(0),
                result: Ok(snapshot),
            };
            let update = session.handle_snapshot_reply(reply, &mut registers);

            assert_eq!(update.ui_state.mode, Mode::Normal);
            assert_eq!(update.ui_state.pending_input, "");
            assert!(matches!(
                update.requests.as_slice(),
                [PlatformRequest::SetSelection {
                    session_id: FieldSessionId(1),
                    operation_id: OperationId(1),
                    start: Utf16Offset(1),
                    length: 0,
                }]
            ));
            assert!(matches!(
                session.execution.pending_request(),
                Some(PendingFieldRequest::SelectionChange {
                    operation_id: OperationId(1),
                    expected_start: Utf16Offset(1),
                    expected_length: 0,
                    planning_text,
                    mode_after_selection: Mode::Normal,
                }) if planning_text == &text
            ));
        }

        #[test]
        fn ignores_reply_for_another_operation() {
            let (mut session, mut registers) =
                independent_session_with_registers();
            session.mode = Mode::Normal;

            session.handle_input_key(
                InputId(1),
                char_input('f'),
                supported_field_facts(),
            );
            session.handle_input_key(
                InputId(2),
                char_input('e'),
                supported_field_facts(),
            );

            let text: Vec<u16> = "hello".encode_utf16().collect();
            let snapshot = FieldSnapshot::new(&text, 0, 0).unwrap();

            let reply = FieldSnapshotReply {
                session_id: session.id,
                operation_id: OperationId(99),
                result: Ok(snapshot),
            };
            let update = session.handle_snapshot_reply(reply, &mut registers);

            assert!(update.requests.is_empty());
            assert_eq!(update.ui_state.mode, Mode::Normal);
            assert_eq!(update.ui_state.pending_input, "");

            assert!(matches!(
                session.execution.pending_request(),
                Some(PendingFieldRequest::Snapshot {
                    operation_id: OperationId(0),
                    purpose: FieldOperationPurpose::ExecuteCommand(
                        VimCommand::Move(VimMotion::FindCharacter {
                            count: 1,
                            landing: FindLanding::OnTarget,
                            direction: FindDirection::Forward,
                            target: 'e',
                        })
                    ),
                })
            ));
        }
    }

    mod handle_input_key {
        use super::*;
        use crate::field_snapshot::FieldSnapshot;
        use crate::motion::FindDirection;

        #[test]
        fn eligible_escape_requests_snapshot_before_entering_normal() {
            let mut session = independent_session(1);

            let response = session.handle_input_key(
                InputId(1),
                KeyInput {
                    key: Key::Escape,
                    modifiers: Modifiers::default(),
                },
                supported_field_facts(),
            );

            assert_eq!(response.decision, KeyHandlingDecision::Consume);
            assert_eq!(response.update.ui_state.mode, Mode::Insert);
            assert!(response.update.ui_state.pending_input.is_empty());
            assert_eq!(response.update.failure, None);
            assert!(matches!(
                response.update.requests.as_slice(),
                [PlatformRequest::ReadFieldSnapshot {
                    session_id: FieldSessionId(1),
                    operation_id: OperationId(0),
                }]
            ));
        }

        #[test]
        fn passes_through_insert_input_without_starting_work() {
            for key in [
                Key::Character('f'),
                Key::Character('j'),
                Key::Character('k'),
            ] {
                let mut session = independent_session(1);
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
        fn defers_busy_input_without_replacing_pending_operation() {
            let (mut session, mut registers) =
                independent_session_with_registers();
            session.mode = Mode::Normal;
            session.handle_input_key(
                InputId(1),
                char_input('f'),
                supported_field_facts(),
            );
            session.handle_input_key(
                InputId(2),
                char_input('e'),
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

            assert_eq!(response.decision, KeyHandlingDecision::Defer);
            assert_eq!(response.update.failure, None);
            assert!(response.update.requests.is_empty());
            assert!(matches!(
                session.execution.pending_request(),
                Some(PendingFieldRequest::Snapshot {
                    operation_id: OperationId(0),
                    purpose: FieldOperationPurpose::ExecuteCommand(
                        VimCommand::Move(VimMotion::FindCharacter {
                            count: 1,
                            landing: FindLanding::OnTarget,
                            direction: FindDirection::Forward,
                            target: 'e',
                        })
                    ),
                })
            ));

            let text: Vec<u16> = "hello".encode_utf16().collect();
            let reply = FieldSnapshotReply {
                session_id: FieldSessionId(1),
                operation_id: OperationId(0),
                result: Ok(FieldSnapshot::new(&text, 0, 0).unwrap()),
            };
            session.handle_snapshot_reply(reply, &mut registers);
            let response = session.handle_input_key(
                InputId(4),
                char_input('f'),
                supported_field_facts(),
            );

            assert_eq!(response.decision, KeyHandlingDecision::Defer);
            assert_eq!(response.update.failure, None);
            assert!(response.update.requests.is_empty());
            assert_eq!(response.update.ui_state.pending_input, "");
            assert!(matches!(
                session.execution.pending_request(),
                Some(PendingFieldRequest::SelectionChange {
                    operation_id: OperationId(1),
                    expected_start: Utf16Offset(1),
                    expected_length: 0,
                    planning_text,
                    mode_after_selection: Mode::Normal,
                }) if planning_text == &text
            ));

            let update =
                session.handle_selection_change_reply(SelectionChangeReply {
                    session_id: FieldSessionId(1),
                    operation_id: OperationId(1),
                    outcome: SelectionChangeOutcome::Finished {
                        readback: Ok(FieldSnapshot::new(&text, 1, 0).unwrap()),
                    },
                });

            assert_eq!(
                update.failure,
                Some(FieldSessionFailure::UnsupportedModifiedInput)
            );
            let mut released = Vec::new();
            for request in update.requests {
                let PlatformRequest::DiscardInputs {
                    session_id,
                    input_ids,
                } = request
                else {
                    panic!("expected only retained input cleanup");
                };
                assert_eq!(session_id, FieldSessionId(1));
                released.extend(input_ids);
            }
            assert_eq!(released, [InputId(3), InputId(4)]);
            assert_eq!(update.ui_state.pending_input, "f");
            assert!(matches!(session.execution, FieldExecutionState::Idle));

            // The queued f is now waiting for its find target.
            let response = session.handle_input_key(
                InputId(5),
                char_input('e'),
                supported_field_facts(),
            );

            assert!(matches!(
                response.update.requests.as_slice(),
                [PlatformRequest::ReadFieldSnapshot { .. }]
            ));
            assert!(matches!(
                session.execution.pending_request(),
                Some(PendingFieldRequest::Snapshot { .. })
            ));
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
                let mut session = independent_session(1);
                session.mode = Mode::Normal;
                session.handle_input_key(
                    InputId(1),
                    char_input('3'),
                    supported_field_facts(),
                );
                session.handle_input_key(
                    InputId(2),
                    char_input('f'),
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
                assert_eq!(response.update.ui_state.notice, None);
                assert!(response.update.requests.is_empty());
                assert_eq!(response.update.ui_state.mode, Mode::Normal);
                assert_eq!(response.update.ui_state.pending_input, "");
                assert!(matches!(session.execution, FieldExecutionState::Idle));

                session.handle_input_key(
                    InputId(4),
                    char_input('f'),
                    supported_field_facts(),
                );
                session.handle_input_key(
                    InputId(5),
                    char_input('e'),
                    supported_field_facts(),
                );
                assert!(matches!(
                    session.execution.pending_request(),
                    Some(PendingFieldRequest::Snapshot {
                        purpose: FieldOperationPurpose::ExecuteCommand(
                            VimCommand::Move(VimMotion::FindCharacter {
                                count: 1,
                                landing: FindLanding::OnTarget,
                                ..
                            })
                        ),
                        ..
                    })
                ));
            }
        }

        #[test]
        fn accepts_shifted_character_as_find_command() {
            let mut session = independent_session(1);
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
                char_input('e'),
                supported_field_facts(),
            );
            assert_eq!(response.update.failure, None);
            assert!(matches!(
                response.update.requests.as_slice(),
                [PlatformRequest::ReadFieldSnapshot { .. }]
            ));
            assert!(matches!(
                session.execution.pending_request(),
                Some(PendingFieldRequest::Snapshot {
                    purpose: FieldOperationPurpose::ExecuteCommand(
                        VimCommand::Move(VimMotion::FindCharacter {
                            count: 1,
                            landing: FindLanding::OnTarget,
                            direction: FindDirection::Backward,
                            target: 'e',
                        })
                    ),
                    ..
                })
            ));
        }

        #[test]
        fn requests_snapshot_only_after_find_target() {
            let mut session = independent_session(1);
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
