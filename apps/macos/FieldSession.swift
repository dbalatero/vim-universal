import Foundation
import VimUniversalCoreFFI

public enum SessionMode: Equatable {
    case insert
    case normal
}

public struct SessionUiState {
    public let mode: SessionMode
    public let pendingInput: String
}

public enum SessionError: Error {
    case apiFailure(UInt32)
    case invalidMode(UInt32)
    case invalidPendingText
    case closedSession
    case inputIdExhausted
    case invalidKeyDecision(UInt32)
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

public enum KeyHandlingDecision: Equatable {
    case passThrough
    case consume
    case deferInput
}

public struct FieldKeyResponse {
    public let decision: KeyHandlingDecision
    public let uiState: SessionUiState
}

public final class FieldSession {
    private var handle: VUSessionHandle?
    public private(set) var uiState: SessionUiState
    private var nextInputId: UInt64 = 1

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

    public func submitKey(_ key: FieldKey, modifiers: KeyModifiers = []) throws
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
            handle, inputId, key.ffiInput(modifiers: modifiers)
        )
        defer { vu_owned_ui_state_free(raw.ui_state) }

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

        let updatedUiState = try decodeSessionUiState(raw.ui_state)
        self.uiState = updatedUiState

        return FieldKeyResponse(decision: decision, uiState: updatedUiState)
    }

    deinit {
        try? close()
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
            start: pointer, count: raw.pending_text_len)

        // Check for UTF8 text
        guard let text = String(bytes: bytes, encoding: .utf8) else {
            throw SessionError.invalidPendingText
        }

        pendingInput = text
    }

    return SessionUiState(mode: mode, pendingInput: pendingInput)
}
