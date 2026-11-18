import VimUniversalCoreFFI
import XCTest

@testable import FieldSession

final class FieldSessionTests: XCTestCase {
    func testCreateAndReleaseSession() {
        let result = vu_session_create()
        defer { vu_owned_ui_state_free(result.ui_state) }

        XCTAssertEqual(result.status, VU_STATUS_OK)
        XCTAssertNotEqual(result.handle, 0)

        guard result.status == VU_STATUS_OK, result.handle != 0 else {
            return
        }

        XCTAssertEqual(vu_session_release(result.handle), VU_STATUS_OK)

        // Second release should be invalid
        XCTAssertEqual(
            vu_session_release(result.handle), VU_STATUS_INVALID_HANDLE)
    }

    func testReleaseRejectsZeroHandle() {
        XCTAssertEqual(
            vu_session_release(0),
            VU_STATUS_INVALID_HANDLE
        )
    }

    func testNewSessionStartsInInsertModeWithNoPendingInput() throws {
        let created = try FieldSession()

        XCTAssertEqual(created.uiState.mode, .insert)
        XCTAssertEqual(created.uiState.pendingInput, "")
    }

    func testCloseCanBeCalledTwice() throws {
        let session = try FieldSession()
        try session.close()
        try session.close()
    }

    func testDecodesNonemptyUTF8IntoIndependentSwiftText() throws {
        // Include multibyte UTF-8 and an embedded NUL to verify byte-length
        // decoding rather than UTF-16 or NUL-terminated decoding.
        let expected = "3fé😀\0x"
        var bytes = Array(expected.utf8)
        let state = try bytes.withUnsafeBufferPointer { buffer in
            try decodeSessionUiState(
                VUOwnedUiState(
                    status: VU_STATUS_OK,
                    mode: VU_MODE_NORMAL,
                    pending_text: buffer.baseAddress,
                    pending_text_len: buffer.count
                ))
        }
        // This fixture is Swift-owned: never pass it to the Rust free function.
        bytes = Array(repeating: 0, count: bytes.count)

        XCTAssertEqual(state.mode, .normal)
        XCTAssertEqual(state.pendingInput, expected)
    }

    func testRejectsInvalidUTF8() throws {
        let bytes: [UInt8] = [0xC3, 0x28]
        try bytes.withUnsafeBufferPointer { buffer in
            XCTAssertThrowsError(
                try decodeSessionUiState(
                    VUOwnedUiState(
                        status: VU_STATUS_OK,
                        mode: VU_MODE_NORMAL,
                        pending_text: buffer.baseAddress,
                        pending_text_len: buffer.count
                    ))
            ) { error in
                guard case SessionError.invalidPendingText = error else {
                    return XCTFail("Expected invalidPendingText, got \(error)")
                }
            }
        }
    }
}
