import AppKit
import XCTest

@testable import VimUniversalBridge

@MainActor
final class FieldSessionControllerTests: XCTestCase {
    // MARK: - focusChanged

    func testDuplicateFocusPreservesPendingFind() async throws {
        let (element, editor) = try await testAXField(
            "a😀i",
            selection: NSRange(location: 1, length: 0)
        )
        let controller = FieldSessionController()
        try controller.focusChanged(to: AXFieldAdapter(element))
        XCTAssertEqual(
            controller.handleKey(.escape, targetPID: getpid()),
            .consume
        )
        try await waitForCaret(at: 0, in: editor)
        XCTAssertEqual(
            controller.handleKey(.character("f"), targetPID: getpid()),
            .consume
        )

        try controller.focusChanged(to: AXFieldAdapter(element))

        XCTAssertEqual(
            controller.handleKey(.character("i"), targetPID: getpid()),
            .consume
        )
        try await waitForCaret(at: 3, in: editor)
    }

    func testSwitchingFieldsStartsTheNewFieldInInsertMode() async throws {
        let first = try await testAXField(
            "first",
            selection: NSRange(location: 1, length: 0)
        )
        let controller = FieldSessionController()
        try controller.focusChanged(to: AXFieldAdapter(first.element))
        XCTAssertEqual(
            controller.handleKey(.escape, targetPID: getpid()),
            .consume
        )
        try await waitForCaret(at: 0, in: first.editor)

        let second = try await testAXField("second")
        try controller.focusChanged(to: AXFieldAdapter(second.element))

        XCTAssertEqual(
            controller.handleKey(.character("f"), targetPID: getpid()),
            .passThrough
        )
    }

    func
        testSwitchingFocusBeforeQueuedWorkRunsPreservesCaretsAndKeepsStatuslineHidden()
        async throws
    {
        let firstCaret = NSRange(location: 2, length: 0)
        let secondCaret = NSRange(location: 4, length: 0)
        let first = try await testAXField(
            "first",
            multiline: true,
            selection: firstCaret
        )
        let second = try await testAXField(
            "second",
            multiline: true,
            selection: secondCaret
        )
        let controller = FieldSessionController()

        // Identify this controller's panel by showing it once on the first field.
        try controller.focusChanged(to: AXFieldAdapter(first.element))
        let visiblePanels = NSApp.windows.filter {
            $0 is NSPanel && $0.isVisible
        }
        XCTAssertEqual(
            controller.handleKey(.escape, targetPID: getpid()),
            .consume
        )
        await waitForQueuedKeyWork()
        let statusline = try XCTUnwrap(
            NSApp.windows.first {
                $0 is NSPanel && $0.isVisible && !visiblePanels.contains($0)
            }
        )

        // Start a fresh Insert session with the original caret.
        try controller.focusChanged(to: nil)
        first.editor.setSelectedRange(firstCaret)
        try controller.focusChanged(to: AXFieldAdapter(first.element))
        XCTAssertFalse(statusline.isVisible)

        XCTAssertEqual(
            controller.handleKey(.escape, targetPID: getpid()),
            .consume
        )
        try controller.focusChanged(to: AXFieldAdapter(second.element))

        await waitForQueuedKeyWork()
        XCTAssertFalse(statusline.isVisible)
        XCTAssertEqual(first.editor.selectedRange(), firstCaret)
        XCTAssertEqual(second.editor.selectedRange(), secondCaret)
    }

    func testReturningToSameFieldDiscardsWorkFromItsPreviousSession()
        async throws
    {
        let caret = NSRange(location: 2, length: 0)
        let first = try await testAXField(
            "first",
            multiline: true,
            selection: caret
        )
        let second = try await testAXField("second")
        let adapter = AXFieldAdapter(first.element)
        let controller = FieldSessionController()
        try controller.focusChanged(to: adapter)

        XCTAssertEqual(
            controller.handleKey(.escape, targetPID: getpid()),
            .consume
        )
        try controller.focusChanged(to: AXFieldAdapter(second.element))
        try controller.focusChanged(to: adapter)

        await waitForQueuedKeyWork()
        XCTAssertEqual(first.editor.selectedRange(), caret)
        XCTAssertEqual(
            controller.handleKey(.character("x"), targetPID: getpid()),
            .passThrough
        )
    }

    func testEscapePassesThroughAfterBlur() async throws {
        let field = try await testAXField("hello")
        let controller = FieldSessionController()
        try controller.focusChanged(to: AXFieldAdapter(field.element))

        try controller.focusChanged(to: nil)

        XCTAssertEqual(
            controller.handleKey(.escape, targetPID: getpid()),
            .passThrough
        )
    }

    // MARK: - handleKey

    func testEscapePassesThroughWithoutAFocusedField() {
        let controller = FieldSessionController()

        XCTAssertEqual(
            controller.handleKey(.escape, targetPID: getpid()),
            .passThrough
        )
    }

    func testKeyForAnotherProcessPreservesPendingFind() async throws {
        let (element, editor) = try await testAXField(
            "a😀i",
            selection: NSRange(location: 1, length: 0)
        )
        let controller = FieldSessionController()
        let fieldPID = getpid()
        let otherPID = getppid()
        try controller.focusChanged(to: AXFieldAdapter(element))

        XCTAssertEqual(
            controller.handleKey(.escape, targetPID: fieldPID),
            .consume
        )
        try await waitForCaret(at: 0, in: editor)
        XCTAssertEqual(
            controller.handleKey(.character("f"), targetPID: fieldPID),
            .consume
        )

        XCTAssertEqual(
            controller.handleKey(.character("i"), targetPID: otherPID),
            .passThrough
        )
        await waitForQueuedKeyWork()
        XCTAssertEqual(editor.selectedRange(), NSRange(location: 0, length: 0))

        XCTAssertEqual(
            controller.handleKey(.character("i"), targetPID: fieldPID),
            .consume
        )
        try await waitForCaret(at: 3, in: editor)
    }

    func testControlEscapePassesThroughInInsertMode() async throws {
        let field = try await testAXField("hello")
        let controller = FieldSessionController()
        try controller.focusChanged(to: AXFieldAdapter(field.element))

        XCTAssertEqual(
            controller.handleKey(
                .escape,
                modifiers: .control,
                targetPID: getpid()
            ),
            .passThrough
        )
    }

    func testFindMovesTheCaretAndInsertReturnsTypingToTheHost() async throws {
        let (element, editor) = try await testAXField(
            "a😀i",
            multiline: true,
            selection: NSRange(location: 1, length: 0)
        )
        let controller = FieldSessionController()
        try controller.focusChanged(to: AXFieldAdapter(element))

        XCTAssertEqual(
            controller.handleKey(.escape, targetPID: getpid()),
            .consume
        )
        try await waitForCaret(at: 0, in: editor)

        XCTAssertEqual(
            controller.handleKey(.character("f"), targetPID: getpid()),
            .consume
        )
        XCTAssertEqual(
            controller.handleKey(.character("i"), targetPID: getpid()),
            .consume
        )
        try await waitForCaret(at: 3, in: editor)

        XCTAssertEqual(
            controller.handleKey(.character("i"), targetPID: getpid()),
            .consume
        )
        XCTAssertEqual(
            controller.handleKey(.character("x"), targetPID: getpid()),
            .passThrough
        )
        editor.insertText("x", replacementRange: editor.selectedRange())
        XCTAssertEqual(editor.string, "a😀xi")
    }
}

// A key decision returns before the requested AX work finishes.
@MainActor
private func waitForQueuedKeyWork() async {
    await withCheckedContinuation { continuation in
        DispatchQueue.main.async { continuation.resume() }
    }
}

@MainActor
private func waitForCaret(
    at offset: Int,
    in editor: NSTextView,
    file: StaticString = #filePath,
    line: UInt = #line
) async throws {
    let expected = NSRange(location: offset, length: 0)
    let deadline = ContinuousClock.now + .seconds(2)
    while editor.selectedRange() != expected && ContinuousClock.now < deadline {
        try await Task.sleep(for: .milliseconds(10))
    }
    XCTAssertEqual(editor.selectedRange(), expected, file: file, line: line)
}
