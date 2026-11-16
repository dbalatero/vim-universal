import VimUniversalCoreFFI
import XCTest

final class RustSessionTests: XCTestCase {
    func testCreateAndReleaseSession() {
        let result = vu_session_create()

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
}
