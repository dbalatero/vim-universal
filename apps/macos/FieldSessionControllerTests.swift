import AppKit
import XCTest

@testable import VimUniversalBridge

@MainActor
final class FieldSessionControllerTests: XCTestCase {
    func testDiscardReleasesInputBeforeReadingSnapshot() throws {
        let session = try FieldSession()
        let field = SnapshotProbeField()
        let facts = try XCTUnwrap(field.readInputFacts())
        let response = try session.submitKey(.escape, facts: facts)
        let request = try XCTUnwrap(response.update.requests.first)
        guard case .readFieldSnapshot(let sessionId, _) = request else {
            return XCTFail("Expected Escape to request a field snapshot")
        }

        let batch = FieldSessionUpdate(
            uiState: response.update.uiState,
            requests: [
                .discardInputs(sessionId: sessionId, inputIds: [7]), request,
            ],
            failure: nil
        )

        let focused = FieldSessionController.FocusedField(
            adapter: field,
            session: session,
            facts: facts,
            processID: getpid(),
        )

        focused.retainedEvents[7] = try XCTUnwrap(CGEvent(source: nil))
        focused.retainedEvents[8] = try XCTUnwrap(CGEvent(source: nil))

        var snapshotReads = 0
        field.onReadSnapshot = { [unowned focused] in
            XCTAssertEqual(Set(focused.retainedEvents.keys), [8])
            snapshotReads += 1
            return .acquisitionFailed
        }

        let update = try FieldSessionController().fulfillPlatformRequests(
            in: batch,
            for: focused,
        )

        XCTAssertEqual(snapshotReads, 1)
        XCTAssertEqual(update.failure, .snapshotAcquisitionFailed)
    }

    // MARK: - focusChanged

    func testDeferredDeliveryPostsRetainedXOnceWhileFieldStaysFocused()
        async throws
    {
        let posts = try await postsAfterDeferredX(switchFocus: false)

        XCTAssertEqual(posts.count, 1)
        let posted = try XCTUnwrap(posts.first)
        XCTAssertEqual(posted.pid, getpid())
        XCTAssertEqual(posted.event.type, .keyDown)
        XCTAssertEqual(posted.event.getIntegerValueField(.keyboardEventKeycode), 7)
        XCTAssertEqual(posted.event.timestamp, 123_456)
    }

    func testFocusChangeBeforeDeferredDeliveryDoesNotPostToEitherField()
        async throws
    {
        let posts = try await postsAfterDeferredX(switchFocus: true)

        XCTAssertTrue(
            posts.isEmpty,
            "A's retained x must never be posted after B takes focus"
        )
    }

    private func postsAfterDeferredX(switchFocus: Bool) async throws
        -> [(event: CGEvent, pid: pid_t)]
    {
        var posts: [(event: CGEvent, pid: pid_t)] = []
        let controller = FieldSessionController(postEvent: { event, pid in
            posts.append((event, pid))
        })
        let a = SnapshotProbeField()
        let b = SnapshotProbeField()
        let text = "one two"
        var caret = 0
        var switchedFocus = false

        a.onReadSnapshot = {
            .available(
                text: text,
                selection: NSRange(location: caret, length: 0)
            )
        }
        a.onSetCaret = { offset in
            caret = Int(offset)
            if caret == 4 && switchFocus {
                // Switch after w moves the caret, before Rust's delivery request is dispatched.
                do {
                    try controller.focusChanged(to: b)
                    switchedFocus = true
                } catch {
                    XCTFail("Could not switch to field B: \(error)")
                }
            }
            return .finished(
                readback: .available(
                    text: text,
                    selection: NSRange(location: caret, length: 0)
                )
            )
        }
        defer { a.onSetCaret = nil }
        try controller.focusChanged(to: a)

        func keyDown(_ keyCode: CGKeyCode) throws -> CGEvent {
            try XCTUnwrap(
                CGEvent(
                    keyboardEventSource: nil,
                    virtualKey: keyCode,
                    keyDown: true
                )
            )
        }
        func press(_ key: FieldKey, _ event: CGEvent) -> KeyHandlingDecision {
            controller.handleKey(key, targetPID: getpid(), event: event)
        }

        XCTAssertEqual(try press(.escape, keyDown(53)), .consume)
        await waitForQueuedKeyWork()
        XCTAssertEqual(try press(.character("w"), keyDown(13)), .consume)
        XCTAssertEqual(try press(.character("i"), keyDown(34)), .deferInput)
        let x = try keyDown(7)
        x.timestamp = 123_456
        XCTAssertEqual(press(.character("x"), x), .deferInput)
        XCTAssertTrue(posts.isEmpty, "Delivery must wait for the caret move")

        await waitForQueuedKeyWork()
        XCTAssertEqual(caret, 4)
        XCTAssertEqual(switchedFocus, switchFocus)
        return posts
    }

    func testDuplicateFocusPreservesPendingFind() async throws {
        let (element, editor) = try await testAXField(
            "a😀i",
            selection: NSRange(location: 1, length: 0)
        )
        let event = try XCTUnwrap(CGEvent(source: nil))
        let controller = FieldSessionController()
        try controller.focusChanged(to: AXFieldAdapter(element))
        XCTAssertEqual(
            controller.handleKey(.escape, targetPID: getpid(), event: event),
            .consume
        )
        try await waitForCaret(at: 0, in: editor)
        XCTAssertEqual(
            controller.handleKey(.character("f"), targetPID: getpid(), event: event),
            .consume
        )

        try controller.focusChanged(to: AXFieldAdapter(element))

        XCTAssertEqual(
            controller.handleKey(.character("i"), targetPID: getpid(), event: event),
            .consume
        )
        try await waitForCaret(at: 3, in: editor)
    }

    func testSwitchingFieldsStartsTheNewFieldInInsertMode() async throws {
        let first = try await testAXField(
            "first",
            selection: NSRange(location: 1, length: 0)
        )
        let event = try XCTUnwrap(CGEvent(source: nil))
        let controller = FieldSessionController()
        try controller.focusChanged(to: AXFieldAdapter(first.element))
        XCTAssertEqual(
            controller.handleKey(.escape, targetPID: getpid(), event: event),
            .consume
        )
        try await waitForCaret(at: 0, in: first.editor)

        let second = try await testAXField("second")
        try controller.focusChanged(to: AXFieldAdapter(second.element))

        XCTAssertEqual(
            controller.handleKey(.character("f"), targetPID: getpid(), event: event),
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
        let event = try XCTUnwrap(CGEvent(source: nil))
        let controller = FieldSessionController()

        // Identify this controller's panel by showing it once on the first field.
        try controller.focusChanged(to: AXFieldAdapter(first.element))
        let visiblePanels = NSApp.windows.filter {
            $0 is NSPanel && $0.isVisible
        }
        XCTAssertEqual(
            controller.handleKey(.escape, targetPID: getpid(), event: event),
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
            controller.handleKey(.escape, targetPID: getpid(), event: event),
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
        let event = try XCTUnwrap(CGEvent(source: nil))
        let controller = FieldSessionController()
        try controller.focusChanged(to: adapter)

        XCTAssertEqual(
            controller.handleKey(.escape, targetPID: getpid(), event: event),
            .consume
        )
        try controller.focusChanged(to: AXFieldAdapter(second.element))
        try controller.focusChanged(to: adapter)

        await waitForQueuedKeyWork()
        XCTAssertEqual(first.editor.selectedRange(), caret)
        XCTAssertEqual(
            controller.handleKey(.character("x"), targetPID: getpid(), event: event),
            .passThrough
        )
    }

    func testEscapePassesThroughAfterBlur() async throws {
        let field = try await testAXField("hello")
        let event = try XCTUnwrap(CGEvent(source: nil))
        let controller = FieldSessionController()
        try controller.focusChanged(to: AXFieldAdapter(field.element))

        try controller.focusChanged(to: nil)

        XCTAssertEqual(
            controller.handleKey(.escape, targetPID: getpid(), event: event),
            .passThrough
        )
    }

    // MARK: - handleKey

    func testEscapePassesThroughWithoutAFocusedField() throws {
        let event = try XCTUnwrap(CGEvent(source: nil))
        let controller = FieldSessionController()

        XCTAssertEqual(
            controller.handleKey(.escape, targetPID: getpid(), event: event),
            .passThrough
        )
    }

    func testKeyForAnotherProcessPreservesPendingFind() async throws {
        let (element, editor) = try await testAXField(
            "a😀i",
            selection: NSRange(location: 1, length: 0)
        )
        let event = try XCTUnwrap(CGEvent(source: nil))
        let controller = FieldSessionController()
        let fieldPID = getpid()
        let otherPID = getppid()
        try controller.focusChanged(to: AXFieldAdapter(element))

        XCTAssertEqual(
            controller.handleKey(.escape, targetPID: fieldPID, event: event),
            .consume
        )
        try await waitForCaret(at: 0, in: editor)
        XCTAssertEqual(
            controller.handleKey(.character("f"), targetPID: fieldPID, event: event),
            .consume
        )

        XCTAssertEqual(
            controller.handleKey(.character("i"), targetPID: otherPID, event: event),
            .passThrough
        )
        await waitForQueuedKeyWork()
        XCTAssertEqual(editor.selectedRange(), NSRange(location: 0, length: 0))

        XCTAssertEqual(
            controller.handleKey(.character("i"), targetPID: fieldPID, event: event),
            .consume
        )
        try await waitForCaret(at: 3, in: editor)
    }

    func testControlEscapePassesThroughInInsertMode() async throws {
        let field = try await testAXField("hello")
        let event = try XCTUnwrap(CGEvent(source: nil))
        let controller = FieldSessionController()
        try controller.focusChanged(to: AXFieldAdapter(field.element))

        XCTAssertEqual(
            controller.handleKey(
                .escape,
                modifiers: .control,
                targetPID: getpid(),
                event: event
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
        let event = try XCTUnwrap(CGEvent(source: nil))
        let controller = FieldSessionController()
        try controller.focusChanged(to: AXFieldAdapter(element))

        XCTAssertEqual(
            controller.handleKey(.escape, targetPID: getpid(), event: event),
            .consume
        )
        try await waitForCaret(at: 0, in: editor)

        XCTAssertEqual(
            controller.handleKey(.character("f"), targetPID: getpid(), event: event),
            .consume
        )
        XCTAssertEqual(
            controller.handleKey(.character("i"), targetPID: getpid(), event: event),
            .consume
        )
        try await waitForCaret(at: 3, in: editor)

        XCTAssertEqual(
            controller.handleKey(.character("i"), targetPID: getpid(), event: event),
            .consume
        )
        XCTAssertEqual(
            controller.handleKey(.character("x"), targetPID: getpid(), event: event),
            .passThrough
        )
        editor.insertText("x", replacementRange: editor.selectedRange())
        XCTAssertEqual(editor.string, "a😀xi")
    }
}

private final class SnapshotProbeField: FieldAdapter {
    var onReadSnapshot: () -> FieldSnapshotOutcome = { .acquisitionFailed }
    var onSetCaret: ((UInt64) -> CaretChangeOutcome)?

    func readSnapshot() -> FieldSnapshotOutcome { onReadSnapshot() }

    func readInputFacts() -> FieldInputFacts? {
        FieldInputFacts(
            canReadTextAndSelection: true,
            canSetSelection: true,
            isPassword: false,
            composition: .inactive
        )
    }

    func setCaret(atUTF16Offset offset: UInt64) -> CaretChangeOutcome {
        if let onSetCaret { return onSetCaret(offset) }
        XCTFail("A failed snapshot should finish without moving the caret")
        return .refusedBeforeChange
    }

    func representsSameField(as other: any FieldAdapter) -> Bool {
        (other as? SnapshotProbeField) === self
    }

    func readVisibleBounds() -> CGRect? { nil }
    func readProcessID() -> pid_t? { getpid() }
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
