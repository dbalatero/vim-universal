use super::protocol::{Mode, OperationId};
use crate::field_session::protocol::VisualSelection;
use crate::grapheme::Utf16Offset;
use crate::pending_command::VimCommand;

#[derive(Clone, Copy)]
pub(super) enum FieldOperationPurpose {
    ExecuteCommand(VimCommand),
    EnterNormalMode,
    ExitVisualMode(VisualSelection),
}

pub(super) struct InFlightOperation {
    request: PendingFieldRequest,
    input_suspended: bool,
}

impl InFlightOperation {
    pub(super) fn suspend_input(&mut self) {
        self.input_suspended = true;
    }
}

pub(super) enum PendingFieldRequest {
    Snapshot {
        operation_id: OperationId,
        purpose: FieldOperationPurpose,
    },
    SelectionChange {
        operation_id: OperationId,
        mode_after_selection: Mode,
        expected_start: Utf16Offset,
        expected_length: u64,
        planning_text: Vec<u16>,
    },
    InputDelivery {
        operation_id: OperationId,
    },
    Deletion {
        operation_id: OperationId,
        expected_text: Vec<u16>,
        expected_caret: Utf16Offset,
        mode_after_deletion: Mode,
        caret_after_deletion: Option<Utf16Offset>,
    },
    Replacement {
        operation_id: OperationId,
        expected_text: Vec<u16>,
        /// Host caret immediately after the inserted text.
        expected_caret: Utf16Offset,
        /// Vim caret to request once the host edit is verified.
        caret_after_replacement: Utf16Offset,
    },
    HistoryStep {
        operation_id: OperationId,
    },
}

pub(super) enum FieldExecutionState {
    Idle,
    InFlight(InFlightOperation),
}

impl FieldExecutionState {
    pub(super) fn reset(&mut self) {
        *self = Self::Idle;
    }

    pub(super) fn pending_request(&self) -> Option<&PendingFieldRequest> {
        match self {
            Self::Idle => None,
            Self::InFlight(operation) => Some(&operation.request),
        }
    }

    pub(super) fn set_pending_request(&mut self, request: PendingFieldRequest) {
        match self {
            Self::Idle => {
                *self = Self::InFlight(InFlightOperation {
                    request,
                    input_suspended: false,
                });
            }
            Self::InFlight(operation) => operation.request = request,
        }
    }

    pub(super) fn operation_id(&self) -> Option<OperationId> {
        match self.pending_request()? {
            PendingFieldRequest::Snapshot { operation_id, .. }
            | PendingFieldRequest::SelectionChange { operation_id, .. }
            | PendingFieldRequest::Deletion { operation_id, .. }
            | PendingFieldRequest::Replacement { operation_id, .. }
            | PendingFieldRequest::HistoryStep { operation_id }
            | PendingFieldRequest::InputDelivery { operation_id } => {
                Some(*operation_id)
            }
        }
    }

    pub(super) fn is_input_suspended(&self) -> bool {
        match self {
            Self::Idle => false,
            Self::InFlight(operation) => operation.input_suspended,
        }
    }
}
