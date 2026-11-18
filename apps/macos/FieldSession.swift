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
}

public final class FieldSession {
    private var handle: VUSessionHandle?
    public private(set) var uiState: SessionUiState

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
