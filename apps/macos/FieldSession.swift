import Foundation
import VimUniversalCoreFFI

public enum CompositionState {
    case inactive
    case active
    case unknown
}

extension CompositionState {
    func ffiState() -> UInt32 {
        switch self {
        case .inactive:
            return UInt32(VU_COMPOSITION_INACTIVE)
        case .active:
            return UInt32(VU_COMPOSITION_ACTIVE)
        case .unknown:
            return UInt32(VU_COMPOSITION_UNKNOWN)
        }
    }
}

public struct FieldInputFacts {
    public let canReadTextAndSelection: Bool
    public let canSetSelection: Bool
    public let isPassword: Bool
    public let composition: CompositionState
    public let isMultiline: Bool

    public init(
        canReadTextAndSelection: Bool,
        canSetSelection: Bool,
        isPassword: Bool,
        composition: CompositionState,
        isMultiline: Bool
    ) {
        self.canReadTextAndSelection = canReadTextAndSelection
        self.canSetSelection = canSetSelection
        self.isPassword = isPassword
        self.composition = composition
        self.isMultiline = isMultiline
    }
}

extension FieldInputFacts {
    func ffiFacts() -> VUFieldInputFacts {
        return VUFieldInputFacts(
            can_read_text_and_selection: canReadTextAndSelection ? 1 : 0,
            can_set_selection: canSetSelection ? 1 : 0,
            is_password: isPassword ? 1 : 0,
            composition: composition.ffiState(),
            is_multiline: isMultiline ? 1 : 0,
        )
    }
}

public enum SessionMode: Equatable {
    case insert
    case normal
    case visual
}

public enum UserFacingNotice: Equatable {
    case warning(UserFacingWarning)
    case error(UserFacingError)
}

public enum UserFacingWarning: Equatable {
    case unsupportedCommand(command: String)
}

public enum UserFacingError: Equatable {
    case selectionReadbackMismatch
    case inputQueueOverflow(limit: UInt32)
}

public struct SessionUiState {
    public let mode: SessionMode
    public let pendingInput: String
    public let notice: UserFacingNotice?
}

public enum SessionError: Error {
    case apiFailure(UInt32)
    case invalidMode(UInt32)
    case invalidPendingText
    case closedSession
    case inputIdExhausted
    case invalidKeyDecision(UInt32)
    case invalidRequestType(UInt32)
    case invalidHistoryDirection(UInt32)
    case unsupportedDeleteRange
    case invalidSessionFailure(UInt32)
    case unexpectedRequestCount(Int)
    case invalidUserFacingNotice
}

public enum FieldKey {
    case character(Unicode.Scalar)
    case escape
}

public struct KeyModifiers: OptionSet, Sendable {
    public let rawValue: UInt32

    public init(rawValue: UInt32) {
        self.rawValue = rawValue
    }

    public static let shift = KeyModifiers(rawValue: VU_MODIFIER_SHIFT)
    public static let control = KeyModifiers(rawValue: VU_MODIFIER_CONTROL)
    public static let alt = KeyModifiers(rawValue: VU_MODIFIER_ALT)
    public static let meta = KeyModifiers(rawValue: VU_MODIFIER_META)
}

extension FieldKey {
    func ffiInput(modifiers: KeyModifiers = []) -> VUKeyInput {
        switch self {
        case .character(let character):
            return VUKeyInput(
                key_type: VU_KEY_CHARACTER,
                character_code_point: character.value,
                modifiers_held: modifiers.rawValue
            )
        case .escape:
            return VUKeyInput(
                key_type: VU_KEY_ESCAPE,
                character_code_point: 0,
                modifiers_held: modifiers.rawValue
            )
        }
    }
}

public enum KeyHandlingDecision: Equatable, Sendable {
    case passThrough
    case consume
    case deferInput
}

public enum FieldSessionFailure: Equatable {
    case selectionChangeRefused
    case snapshotAcquisitionFailed
    case fieldTargetUnavailable
    case invalidPlanningContext
    case selectionReadbackMismatch
    case deletionReadbackMismatch
    case replacementReadbackMismatch
    case selectionReadbackUnavailable
    case unsupportedModifiedInput
    case sessionBusy
    case queueOverflowFailure
}

extension FieldSessionFailure {
    static func decode(_ code: UInt32) throws -> Self? {
        switch code {
        case VU_SESSION_FAILURE_NONE:
            return nil
        case VU_SESSION_FAILURE_SELECTION_CHANGE_REFUSED:
            return .selectionChangeRefused
        case VU_SESSION_FAILURE_SNAPSHOT_ACQUISITION_FAILED:
            return .snapshotAcquisitionFailed
        case VU_SESSION_FAILURE_FIELD_TARGET_UNAVAILABLE:
            return .fieldTargetUnavailable
        case VU_SESSION_FAILURE_INVALID_PLANNING_CONTEXT:
            return .invalidPlanningContext
        case VU_SESSION_FAILURE_DELETION_READBACK_MISMATCH:
            return .deletionReadbackMismatch
        case VU_SESSION_FAILURE_REPLACEMENT_READBACK_MISMATCH:
            return .replacementReadbackMismatch
        case VU_SESSION_FAILURE_SELECTION_READBACK_MISMATCH:
            return .selectionReadbackMismatch
        case VU_SESSION_FAILURE_SELECTION_READBACK_UNAVAILABLE:
            return .selectionReadbackUnavailable
        case VU_SESSION_FAILURE_UNSUPPORTED_MODIFIED_INPUT:
            return .unsupportedModifiedInput
        case VU_SESSION_FAILURE_SESSION_BUSY:
            return .sessionBusy
        case VU_SESSION_FAILURE_QUEUE_OVERFLOW_FAILURE:
            return .queueOverflowFailure
        default:
            throw SessionError.invalidSessionFailure(code)
        }
    }
}

public struct FieldSessionUpdate {
    public let uiState: SessionUiState
    public let requests: [PlatformRequest]
    public let failure: FieldSessionFailure?
}

public struct FieldKeyResponse {
    public let decision: KeyHandlingDecision
    public let update: FieldSessionUpdate
    public let inputId: UInt64
}

public enum HistoryDirection {
    case undo
    case redo

    init(_ raw: UInt32) throws {
        switch raw {
        case VU_HISTORY_DIRECTION_UNDO:
            self = .undo
        case VU_HISTORY_DIRECTION_REDO:
            self = .redo
        default:
            throw SessionError.invalidHistoryDirection(raw)
        }
    }
}

public enum PlatformRequest {
    case readFieldSnapshot(sessionId: UInt64, operationId: UInt64)
    case highlightRange(
        sessionId: UInt64,
        utf16Start: UInt64,
        utf16Length: UInt64
    )
    case setSelection(
        sessionId: UInt64,
        operationId: UInt64,
        utf16Start: UInt64,
        utf16Length: UInt64
    )
    case deleteRange(
        sessionId: UInt64,
        operationId: UInt64,
        utf16Start: UInt64,
        utf16Length: UInt64
    )
    case replaceRange(
        sessionId: UInt64,
        operationId: UInt64,
        utf16Start: UInt64,
        utf16Length: UInt64,
        replacement: [UInt16]
    )
    case discardInputs(sessionId: UInt64, inputIds: [UInt64])
    case deliverInputs(
        sessionId: UInt64,
        operationId: UInt64,
        inputIds: [UInt64]
    )
    case historyStep(
        sessionId: UInt64,
        operationId: UInt64,
        direction: HistoryDirection
    )
}

public enum InputDeliveryOutcome {
    case delivered
    case refused
    case partial
    case unresolved
}

extension PlatformRequest {
    init(_ raw: VUPlatformRequest) throws {
        switch raw.request_type {
        case VU_REQUEST_READ_FIELD_SNAPSHOT:
            self = .readFieldSnapshot(
                sessionId: raw.session_id,
                operationId: raw.operation_id
            )
        case VU_REQUEST_HIGHLIGHT_RANGE:
            self = .highlightRange(
                sessionId: raw.session_id,
                utf16Start: raw.range_start,
                utf16Length: raw.range_length
            )
        case VU_REQUEST_SET_SELECTION:
            self = .setSelection(
                sessionId: raw.session_id,
                operationId: raw.operation_id,
                utf16Start: raw.range_start,
                utf16Length: raw.range_length
            )
        case VU_REQUEST_DELETE_RANGE:
            self = .deleteRange(
                sessionId: raw.session_id,
                operationId: raw.operation_id,
                utf16Start: raw.range_start,
                utf16Length: raw.range_length
            )
        case VU_REQUEST_REPLACE_RANGE:
            let replacement = UnsafeBufferPointer(
                start: raw.replacement,
                count: raw.replacement_len
            )

            // Copy before the enclosing Rust update is freed.
            self = .replaceRange(
                sessionId: raw.session_id,
                operationId: raw.operation_id,
                utf16Start: raw.range_start,
                utf16Length: raw.range_length,
                replacement: Array(replacement)
            )
        case VU_REQUEST_DISCARD_INPUTS:
            let ids = UnsafeBufferPointer(
                start: raw.input_ids,
                count: raw.input_ids_len
            )

            self = .discardInputs(
                sessionId: raw.session_id,
                inputIds: Array(ids),
            )
        case VU_REQUEST_DELIVER_INPUTS:
            let ids = UnsafeBufferPointer(
                start: raw.input_ids,
                count: raw.input_ids_len
            )

            self = .deliverInputs(
                sessionId: raw.session_id,
                operationId: raw.operation_id,
                inputIds: Array(ids),
            )
        case VU_REQUEST_HISTORY_STEP:
            self = .historyStep(
                sessionId: raw.session_id,
                operationId: raw.operation_id,
                direction: try HistoryDirection(raw.history_direction)
            )
        default:
            throw SessionError.invalidRequestType(raw.request_type)
        }
    }
}

public enum FieldSnapshotOutcome {
    case available(text: String, selection: NSRange)
    case acquisitionFailed
    case targetUnavailable
}

enum HistoryStepOutcome {
    case notPosted(readback: FieldSnapshotOutcome)
    case posted(readback: FieldSnapshotOutcome)
}

public enum SelectionChangeOutcome {
    case unresolved
    case refusedBeforeChange
    case finished(readback: FieldSnapshotOutcome)
}

public final class FieldSession {
    private var handle: VUSessionHandle?
    public private(set) var uiState: SessionUiState
    private var nextInputId: UInt64 = 1

    deinit {
        try? close()
    }

    public init() throws {
        // We need to explicitly free the passed in ui_state here
        let raw = vu_session_create()
        defer { vu_owned_ui_state_free(raw.ui_state) }

        guard raw.status == VU_STATUS_OK else {
            throw SessionError.apiFailure(raw.status)
        }

        // Ensure we also release/cleanup this session if decoding throws
        var handedOff = false
        defer {
            if !handedOff {
                _ = vu_session_release(raw.handle)
            }
        }

        uiState = try decodeSessionUiState(raw.ui_state)
        handle = raw.handle
        handedOff = true
    }

    public func close() throws {
        guard let handle else { return }

        let status = vu_session_release(handle)
        switch status {
        case VU_STATUS_OK, VU_STATUS_INVALID_HANDLE:
            self.handle = nil
        default:
            throw SessionError.apiFailure(status)
        }
    }

    public func submitKey(
        _ key: FieldKey,
        modifiers: KeyModifiers = [],
        facts: FieldInputFacts
    ) throws
        -> FieldKeyResponse
    {
        guard let handle else {
            throw SessionError.closedSession
        }

        let (followingId, overflow) = nextInputId.addingReportingOverflow(1)
        guard !overflow else {
            throw SessionError.inputIdExhausted
        }

        let inputId = nextInputId
        nextInputId = followingId

        let raw = vu_session_submit_key(
            handle,
            inputId,
            key.ffiInput(modifiers: modifiers),
            facts.ffiFacts()
        )
        defer { vu_owned_session_update_free(raw.update) }

        // Check status and decode the response
        guard raw.status == VU_STATUS_OK else {
            if raw.status == VU_STATUS_INVALID_HANDLE {
                self.handle = nil
            }
            throw SessionError.apiFailure(raw.status)
        }

        let decision: KeyHandlingDecision
        switch raw.decision {
        case VU_KEY_PASS_THROUGH:
            decision = .passThrough
        case VU_KEY_CONSUME:
            decision = .consume
        case VU_KEY_DEFER:
            decision = .deferInput
        default:
            throw SessionError.invalidKeyDecision(raw.decision)
        }

        let update = try decodeSessionUpdate(raw.update)
        self.uiState = update.uiState

        return FieldKeyResponse(
            decision: decision,
            update: update,
            inputId: inputId,
        )
    }

    func replyToDeletion(
        sessionId: UInt64,
        operationId: UInt64,
        outcome: FieldSnapshotOutcome
    ) throws -> FieldSessionUpdate {
        try replyWithReadback(outcome) { handle, status, snapshot in
            let reply = VUDeletionReply(
                session_id: sessionId,
                operation_id: operationId,
                readback_outcome: status,
                readback: snapshot
            )
            return vu_session_reply_to_deletion(handle, reply)
        }
    }

    func replyToReplacement(
        sessionId: UInt64,
        operationId: UInt64,
        outcome: FieldSnapshotOutcome
    ) throws -> FieldSessionUpdate {
        try replyWithReadback(outcome) { handle, status, snapshot in
            let reply = VUReplacementReply(
                session_id: sessionId,
                operation_id: operationId,
                readback_outcome: status,
                readback: snapshot
            )
            return vu_session_reply_to_replacement(handle, reply)
        }
    }

    func replyToHistoryStep(
        sessionId: UInt64,
        operationId: UInt64,
        outcome: HistoryStepOutcome
    ) throws -> FieldSessionUpdate {
        let (posted, readback): (UInt32, FieldSnapshotOutcome) =
            switch outcome {
            case .posted(let snapshot): (1, snapshot)
            case .notPosted(let snapshot): (0, snapshot)
            }

        return try replyWithReadback(readback) { handle, status, snapshot in
            let reply = VUHistoryStepReply(
                session_id: sessionId,
                operation_id: operationId,
                posted: posted,
                readback_outcome: status,
                readback: snapshot
            )
            return vu_session_reply_to_history_step(handle, reply)
        }
    }

    private func replyWithReadback(
        _ outcome: FieldSnapshotOutcome,
        send: (VUSessionHandle, UInt32, VUFieldSnapshot) ->
            VUSessionUpdateResult
    ) throws -> FieldSessionUpdate {
        guard let handle else { throw SessionError.closedSession }

        let raw: VUSessionUpdateResult
        switch outcome {
        case .available(let text, let selection):
            guard let start = UInt64(exactly: selection.location),
                let length = UInt64(exactly: selection.length)
            else {
                return try replyWithReadback(.acquisitionFailed, send: send)
            }

            let units = Array(text.utf16)
            raw = units.withUnsafeBufferPointer { buffer in
                let snapshot = VUFieldSnapshot(
                    text: buffer.baseAddress,
                    text_len: buffer.count,
                    selection: VUSelection(start: start, length: length)
                )

                return send(handle, VU_SNAPSHOT_OUTCOME_AVAILABLE, snapshot)
            }
        case .acquisitionFailed:
            raw = send(
                handle,
                VU_SNAPSHOT_OUTCOME_ACQUISITION_FAILED,
                VUFieldSnapshot()
            )
        case .targetUnavailable:
            raw = send(
                handle,
                VU_SNAPSHOT_OUTCOME_TARGET_UNAVAILABLE,
                VUFieldSnapshot()
            )
        }
        defer { vu_owned_session_update_free(raw.update) }

        // A rejected payload leaves this operation waiting for a valid reply.
        if raw.status == VU_STATUS_INVALID_SNAPSHOT, case .available = outcome {
            return try replyWithReadback(.acquisitionFailed, send: send)
        }

        guard raw.status == VU_STATUS_OK else {
            if raw.status == VU_STATUS_INVALID_HANDLE {
                self.handle = nil
            }
            throw SessionError.apiFailure(raw.status)
        }

        let update = try decodeSessionUpdate(raw.update)
        self.uiState = update.uiState
        return update
    }

    func replyToSnapshot(
        sessionId: UInt64,
        operationId: UInt64,
        outcome: FieldSnapshotOutcome
    ) throws -> FieldSessionUpdate {
        guard let handle else { throw SessionError.closedSession }

        var reply = VUFieldSnapshotReply()
        reply.session_id = sessionId
        reply.operation_id = operationId

        let raw: VUSessionUpdateResult
        switch outcome {
        case .available(let text, let selection):
            guard let start = UInt64(exactly: selection.location),
                let length = UInt64(exactly: selection.length)
            else {
                return try replyToSnapshot(
                    sessionId: sessionId,
                    operationId: operationId,
                    outcome: .acquisitionFailed
                )
            }

            reply.outcome = VU_SNAPSHOT_OUTCOME_AVAILABLE

            let units = Array(text.utf16)
            raw = units.withUnsafeBufferPointer { buffer in
                reply.snapshot = VUFieldSnapshot(
                    text: buffer.baseAddress,
                    text_len: buffer.count,
                    selection: VUSelection(start: start, length: length)
                )
                return vu_session_reply_to_snapshot(handle, reply)
            }
        case .acquisitionFailed:
            reply.outcome = VU_SNAPSHOT_OUTCOME_ACQUISITION_FAILED
            raw = vu_session_reply_to_snapshot(handle, reply)
        case .targetUnavailable:
            reply.outcome = VU_SNAPSHOT_OUTCOME_TARGET_UNAVAILABLE
            raw = vu_session_reply_to_snapshot(handle, reply)
        }
        defer { vu_owned_session_update_free(raw.update) }

        // A rejected payload leaves this operation waiting for a valid reply.
        if raw.status == VU_STATUS_INVALID_SNAPSHOT, case .available = outcome {
            return try replyToSnapshot(
                sessionId: sessionId,
                operationId: operationId,
                outcome: .acquisitionFailed
            )
        }

        guard raw.status == VU_STATUS_OK else {
            if raw.status == VU_STATUS_INVALID_HANDLE {
                self.handle = nil
            }
            throw SessionError.apiFailure(raw.status)
        }

        let update = try decodeSessionUpdate(raw.update)
        self.uiState = update.uiState
        return update
    }

    public func replyToInputDelivery(
        sessionId: UInt64,
        operationId: UInt64,
        outcome: InputDeliveryOutcome
    ) throws -> FieldSessionUpdate {
        guard let handle else { throw SessionError.closedSession }

        let rawOutcome: UInt32

        switch outcome {
        case .delivered:
            rawOutcome = VU_INPUT_DELIVERY_OUTCOME_DELIVERED
        case .refused:
            rawOutcome = VU_INPUT_DELIVERY_OUTCOME_REFUSED
        case .partial:
            rawOutcome = VU_INPUT_DELIVERY_OUTCOME_PARTIAL
        case .unresolved:
            rawOutcome = VU_INPUT_DELIVERY_OUTCOME_UNRESOLVED
        }

        let raw = vu_session_reply_to_input_delivery(
            handle,
            VUInputDeliveryReply(
                session_id: sessionId,
                operation_id: operationId,
                outcome: rawOutcome
            )
        )
        defer { vu_owned_session_update_free(raw.update) }

        guard raw.status == VU_STATUS_OK else {
            if raw.status == VU_STATUS_INVALID_HANDLE {
                self.handle = nil
            }
            throw SessionError.apiFailure(raw.status)
        }

        let update = try decodeSessionUpdate(raw.update)
        self.uiState = update.uiState
        return update
    }

    func replyToSelectionChange(
        sessionId: UInt64,
        operationId: UInt64,
        outcome: SelectionChangeOutcome
    ) throws -> FieldSessionUpdate {
        guard let handle else { throw SessionError.closedSession }

        var reply = VUSelectionChangeReply()
        reply.session_id = sessionId
        reply.operation_id = operationId

        let raw: VUSessionUpdateResult
        switch outcome {
        case .unresolved:
            reply.outcome = VU_SELECTION_CHANGE_OUTCOME_UNRESOLVED
            raw = vu_session_reply_to_selection_change(handle, reply)
        case .refusedBeforeChange:
            reply.outcome = VU_SELECTION_CHANGE_OUTCOME_REFUSED_BEFORE_CHANGE
            raw = vu_session_reply_to_selection_change(handle, reply)
        case .finished(let readback):
            reply.outcome = VU_SELECTION_CHANGE_OUTCOME_FINISHED

            return try replyWithReadback(readback) { handle, status, snapshot in
                reply.readback_outcome = status
                reply.readback = snapshot
                return vu_session_reply_to_selection_change(handle, reply)
            }
        }
        defer { vu_owned_session_update_free(raw.update) }

        guard raw.status == VU_STATUS_OK else {
            if raw.status == VU_STATUS_INVALID_HANDLE {
                self.handle = nil
            }
            throw SessionError.apiFailure(raw.status)
        }

        let update = try decodeSessionUpdate(raw.update)
        self.uiState = update.uiState
        return update
    }

    func decodeSessionUpdate(_ update: VUOwnedSessionUpdate) throws
        -> FieldSessionUpdate
    {
        let failure = try FieldSessionFailure.decode(update.failure)

        let buffer = UnsafeBufferPointer(
            start: update.requests,
            count: update.requests_len
        )
        let requests = try buffer.map { try PlatformRequest($0) }

        let updatedUiState = try decodeSessionUiState(update.ui_state)

        return FieldSessionUpdate(
            uiState: updatedUiState,
            requests: requests,
            failure: failure
        )
    }
}

func decodeUserFacingNotice(_ raw: VUUserFacingNotice) throws
    -> UserFacingNotice?
{
    switch (raw.severity, raw.code) {
    case (VU_USER_NOTICE_TYPE_NONE, _):
        return nil

    case (
        VU_USER_NOTICE_TYPE_WARNING, VU_USER_NOTICE_WARNING_UNSUPPORTED_COMMAND
    ):
        guard let pointer = raw.command_keys, raw.command_keys_len > 0 else {
            throw SessionError.invalidUserFacingNotice
        }

        let bytes = UnsafeBufferPointer(
            start: pointer,
            count: raw.command_keys_len
        )

        guard let command = String(bytes: bytes, encoding: .utf8) else {
            throw SessionError.invalidUserFacingNotice
        }

        return UserFacingNotice.warning(
            UserFacingWarning.unsupportedCommand(command: command)
        )

    case (VU_USER_NOTICE_TYPE_ERROR, VU_USER_NOTICE_ERROR_INPUT_QUEUE_OVERFLOW):
        return UserFacingNotice.error(
            UserFacingError.inputQueueOverflow(limit: raw.queue_limit)
        )
    case (
        VU_USER_NOTICE_TYPE_ERROR,
        VU_USER_NOTICE_ERROR_SELECTION_READBACK_MISMATCH
    ):
        return UserFacingNotice.error(UserFacingError.selectionReadbackMismatch)

    default:
        throw SessionError.invalidUserFacingNotice
    }
}

// Borrows the raw buffer only during this call; the caller retains cleanup
// responsibility. The returned String owns its bytes independently.
func decodeSessionUiState(_ raw: VUOwnedUiState) throws -> SessionUiState {
    guard raw.status == VU_STATUS_OK else {
        throw SessionError.apiFailure(raw.status)
    }

    // Decode the mode
    let mode: SessionMode
    switch raw.mode {
    case VU_MODE_INSERT:
        mode = .insert
    case VU_MODE_NORMAL:
        mode = .normal
    case VU_MODE_VISUAL:
        mode = .visual
    default:
        throw SessionError.invalidMode(raw.mode)
    }

    // Copy
    let pendingInput: String
    if raw.pending_text_len == 0 {
        pendingInput = ""
    } else {
        guard let pointer = raw.pending_text else {
            throw SessionError.invalidPendingText
        }

        // Borrow the Rust allocation
        let bytes = UnsafeBufferPointer(
            start: pointer,
            count: raw.pending_text_len
        )

        // Check for UTF8 text
        guard let text = String(bytes: bytes, encoding: .utf8) else {
            throw SessionError.invalidPendingText
        }

        pendingInput = text
    }

    let notice = try decodeUserFacingNotice(raw.notice)

    return SessionUiState(
        mode: mode,
        pendingInput: pendingInput,
        notice: notice
    )
}
