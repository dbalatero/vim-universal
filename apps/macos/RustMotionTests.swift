import VimUniversalBridge
import XCTest

final class RustMotionTests: XCTestCase {
    func testASCIISelectionsRoundTrip() throws {
        for selection in [
            Selection(start: 3, length: 0),
            Selection(start: 1, length: 2),
        ] {
            let result = try validateFieldSnapshot(
                text: "abc",
                selection: selection
            )

            XCTAssertEqual(result.start, selection.start)
            XCTAssertEqual(result.length, selection.length)
        }
    }

    func testEmojiSelectionRoundTrips() throws {
        let result = try validateFieldSnapshot(
            text: "a😀b",
            selection: Selection(start: 1, length: 2)
        )

        XCTAssertEqual(result.start, 1)
        XCTAssertEqual(result.length, 2)
    }

    func testCaretAfterEmojiRoundTrips() throws {
        let result = try validateFieldSnapshot(
            text: "a😀b",
            selection: Selection(start: 3, length: 0)
        )

        XCTAssertEqual(result.start, 3)
        XCTAssertEqual(result.length, 0)
    }

    func testEmptyTextCaretRoundTrips() throws {
        let result = try validateFieldSnapshot(
            text: "",
            selection: Selection(start: 0, length: 0)
        )

        XCTAssertEqual(result.start, 0)
        XCTAssertEqual(result.length, 0)
    }

    func testInvalidSelectionsThrowSnapshotError() {
        let cases: [(text: String, selection: Selection)] = [
            ("abc", Selection(start: 2, length: 2)),
            ("a😀b", Selection(start: 2, length: 0)),
            ("", Selection(start: 0, length: 1)),
        ]

        for (text, selection) in cases {
            XCTAssertThrowsError(
                try validateFieldSnapshot(text: text, selection: selection)
            ) { error in
                guard let snapshotError = error as? FieldSnapshotError,
                    case .invalidSnapshot = snapshotError
                else {
                    XCTFail("Expected invalidSnapshot, got \(error)")
                    return
                }
            }
        }
    }
}
