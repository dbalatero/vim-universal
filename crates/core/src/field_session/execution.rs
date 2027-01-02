use super::protocol::{Mode, OperationId};
use crate::field_session::protocol::VisualSelection;
use crate::grapheme::Utf16Offset;
use crate::pending_command::VimCommand;
use crate::registers::{RegisterOperation, RegisterTarget, RegisterValue};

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

pub(super) struct PendingRegisterWrite {
    pub(super) target: RegisterTarget,
    pub(super) operation: RegisterOperation,
    pub(super) value: RegisterValue,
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
        register_write: PendingRegisterWrite,
    },
    Replacement {
        operation_id: OperationId,
        expected_text: Vec<u16>,
        /// Host caret immediately after the inserted text.
        expected_caret: Utf16Offset,
        /// Vim caret to request once the host edit is verified.
        caret_after_replacement: Utf16Offset,
        /// r, normal p/P, and visual P do not write the register
        register_write: Option<PendingRegisterWrite>,
        mode_after_replacement: Mode,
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
    /// Returns ownership of the previous pending request, or `None` if idle.
    ///
    /// Passing `Some(request)` installs the next request and preserves any
    /// input suspension. Passing `None` returns to idle and clears suspension.
    pub(super) fn transition_to(
        &mut self,
        next: Option<PendingFieldRequest>,
    ) -> Option<PendingFieldRequest> {
        let new_state = match next {
            None => Self::Idle,
            Some(request) => Self::InFlight(InFlightOperation {
                request,
                input_suspended: self.is_input_suspended(),
            }),
        };

        let previous = std::mem::replace(self, new_state);

        match previous {
            FieldExecutionState::Idle => None,
            FieldExecutionState::InFlight(operation) => Some(operation.request),
        }
    }

    pub(super) fn reset(&mut self) {
        self.transition_to(None);
    }

    pub(super) fn pending_request(&self) -> Option<&PendingFieldRequest> {
        match self {
            Self::Idle => None,
            Self::InFlight(operation) => Some(&operation.request),
        }
    }

    pub(super) fn set_pending_request(&mut self, request: PendingFieldRequest) {
        self.transition_to(Some(request));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn returns_previous_request_and_preserves_suspension_until_idle() {
        let mut state = FieldExecutionState::Idle;
        let snapshot = PendingFieldRequest::Snapshot {
            operation_id: OperationId(1),
            purpose: FieldOperationPurpose::EnterNormalMode,
        };
        let selection = PendingFieldRequest::SelectionChange {
            operation_id: OperationId(2),
            mode_after_selection: Mode::Normal,
            expected_start: Utf16Offset(0),
            expected_length: 0,
            planning_text: "one".encode_utf16().collect(),
        };

        assert!(state.transition_to(None).is_none());
        assert!(state.pending_request().is_none());

        assert!(state.transition_to(Some(snapshot)).is_none());
        assert_eq!(state.operation_id(), Some(OperationId(1)));
        assert!(!state.is_input_suspended());

        let FieldExecutionState::InFlight(operation) = &mut state else {
            panic!("expected a pending snapshot");
        };
        operation.suspend_input();

        let previous = state.transition_to(Some(selection));

        assert_eq!(state.operation_id(), Some(OperationId(2)));
        assert!(state.is_input_suspended());
        assert!(matches!(
            previous,
            Some(PendingFieldRequest::Snapshot {
                operation_id: OperationId(1),
                ..
            })
        ));

        let previous = state.transition_to(None);

        assert!(state.pending_request().is_none());
        assert!(!state.is_input_suspended());
        assert!(matches!(
            previous,
            Some(PendingFieldRequest::SelectionChange {
                operation_id: OperationId(2),
                ..
            })
        ));
    }
}
