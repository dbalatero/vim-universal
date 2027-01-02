import AppKit
import Carbon.HIToolbox
import XCTest

@testable import VimUniversalBridge

private final class TestClipboard {
    var text: String?
}

@MainActor
private func testController(
    clipboard: TestClipboard = TestClipboard(),
    postEvent: @escaping (CGEvent, pid_t) -> Void = { _, _ in
        XCTFail("Unexpected key event")
    }
) -> FieldSessionController {
    FieldSessionController(
        readClipboard: { clipboard.text },
        writeClipboard: { text in
            clipboard.text = text
            return true
        },
        postEvent: postEvent
    )
}

@MainActor
final class FieldSessionControllerTests: XCTestCase {
    func testClipboardReadCallsTheReaderOncePerRequest() async throws {
        for text: String? in [nil, "", "e\u{301}\0\u{1F600}\r\n"] {
            let field = SnapshotProbeField()
            let session = try FieldSession()
            let focused = FieldSessionController.FocusedField(
                adapter: field,
                session: session,
                facts: try XCTUnwrap(field.readInputFacts()),
                processID: getpid()
            )
            var reads = 0
            let controller = FieldSessionController(
                readClipboard: {
                    reads += 1
                    return text
                },
                writeClipboard: { _ in
                    XCTFail("Unexpected clipboard write")
                    return false
                },
                postEvent: { _, _ in XCTFail("Unexpected key event") }
            )
            var editor = BridgeTestField(text: "cat")
            _ = try editor.finishMotion(
                session.submitKey(.escape, facts: focused.facts),
                in: session
            )

            let put = try session.submitKey(
                .character("p"),
                facts: focused.facts
            )
            let result = try await controller.fulfillPlatformRequests(
                in: put.update,
                for: focused
            )

            XCTAssertEqual(reads, 1)
            XCTAssertNil(result.failure)
            if text == nil {
                XCTAssertTrue(result.requests.isEmpty)
            } else {
                guard case .readFieldSnapshot? = result.requests.first else {
                    return XCTFail("Expected a snapshot for readable text")
                }
            }
        }
    }

    func testClipboardWriteCompletesOnceOnSuccessAndFailure() async throws {
        for success in [true, false] {
            let field = SnapshotProbeField()
            let session = try FieldSession()
            let focused = FieldSessionController.FocusedField(
                adapter: field,
                session: session,
                facts: try XCTUnwrap(field.readInputFacts()),
                processID: getpid()
            )
            var writes: [String] = []
            let controller = FieldSessionController(
                readClipboard: {
                    XCTFail("Unexpected clipboard read")
                    return nil
                },
                writeClipboard: { text in
                    writes.append(text)
                    return success
                },
                postEvent: { _, _ in XCTFail("Unexpected key event") }
            )
            var editor = BridgeTestField(text: "cat")
            _ = try editor.finishMotion(
                session.submitKey(.escape, facts: focused.facts),
                in: session
            )
            field.onReadSnapshot = {
                .available(
                    text: "cat",
                    selection: NSRange(location: 0, length: 0)
                )
            }

            _ = try session.submitKey(.character("y"), facts: focused.facts)
            let yank = try session.submitKey(
                .character("y"),
                facts: focused.facts
            )
            let result = try await controller.fulfillPlatformRequests(
                in: yank.update,
                for: focused
            )

            XCTAssertEqual(writes, ["cat\n"])
            XCTAssertNil(result.failure)
            XCTAssertTrue(result.requests.isEmpty)

            let next = try session.submitKey(
                .character("i"),
                facts: focused.facts
            )
            XCTAssertEqual(next.update.uiState.mode, .insert)
        }
    }

    func testYankHighlightLeavesTheNativeSelectionAlone() async throws {
        let field = SnapshotProbeField()
        let session = try FieldSession()
        let facts = try XCTUnwrap(field.readInputFacts())
        var editor = BridgeTestField(text: "one two")
        _ = try editor.finishMotion(
            session.submitKey(.escape, facts: facts),
            in: session
        )
        let clipboard = TestClipboard()
        let controller = testController(clipboard: clipboard)
        let focused = FieldSessionController.FocusedField(
            adapter: field,
            session: session,
            facts: facts,
            processID: getpid()
        )

        _ = try session.submitKey(.character("y"), facts: facts)
        let motion = try session.submitKey(.character("w"), facts: facts)
        guard
            case .readFieldSnapshot(let id, let operation)? =
                motion.update.requests.first
        else { return XCTFail("Expected a snapshot request") }
        let yank = try session.replyToSnapshot(
            sessionId: id,
            operationId: operation,
            outcome: .available(
                text: editor.text,
                selection: NSRange(location: editor.caret, length: 0)
            )
        )
        guard case .highlightRange(_, 0, 4)? = yank.requests.first else {
            return XCTFail("Expected a highlight over the first word and space")
        }

        let result = try await controller.fulfillPlatformRequests(
            in: yank,
            for: focused
        )

        XCTAssertNil(result.failure)
        XCTAssertEqual(clipboard.text, "one ")
        XCTAssertTrue(result.requests.isEmpty)
    }

    func testEscapeEntersNormalAfterStaleSelectionReadback() async throws {
        let field = SnapshotProbeField()
        let original = FieldSnapshotOutcome.available(
            text: "one two",
            selection: NSRange(location: 1, length: 0)
        )
        let moved = FieldSnapshotOutcome.available(
            text: "one two",
            selection: NSRange(location: 0, length: 0)
        )
        var writes: [UInt64] = []
        let reread = XCTestExpectation(
            description: "Read the caret after the stale result"
        )

        field.onReadSnapshot = {
            guard !writes.isEmpty else { return original }
            reread.fulfill()
            return moved
        }
        field.onSetSelection = { offset, length in
            XCTAssertEqual(length, 0)
            writes.append(offset)
            return .finished(readback: original)
        }

        let controller = testController()
        try controller.focusChanged(to: field)
        let event = try XCTUnwrap(CGEvent(source: nil))

        let escape = controller.handleKey(
            .escape,
            targetPID: getpid(),
            event: event
        )

        XCTAssertEqual(escape, .consume)
        let result = await XCTWaiter.fulfillment(of: [reread], timeout: 1)
        XCTAssertEqual(
            result,
            .completed,
            "Expected a fresh snapshot after the stale readback"
        )
        XCTAssertEqual(writes, [0])

        // A Normal-mode prefix is consumed without another snapshot.
        let prefix = controller.handleKey(
            .character("d"),
            targetPID: getpid(),
            event: event
        )

        XCTAssertEqual(prefix, .consume)
    }

    func testCaretPollingTimesOutIfSelectionNeverCollapses() async throws {
        let field = SnapshotProbeField()
        let selected = FieldSnapshotOutcome.available(
            text: "one two",
            selection: NSRange(location: 0, length: 1)
        )
        var reads = 0
        var writes: [UInt64] = []
        field.onReadSnapshot = {
            reads += 1
            return selected
        }
        field.onSetSelection = { offset, length in
            XCTAssertEqual(length, 0)
            writes.append(offset)
            return .finished(readback: selected)
        }

        let controller = testController()
        try controller.focusChanged(to: field)
        let event = try XCTUnwrap(CGEvent(source: nil))

        let escape = controller.handleKey(
            .escape,
            targetPID: getpid(),
            event: event
        )

        XCTAssertEqual(escape, .consume)
        await waitForQueuedKeyWork()

        // A mismatch at the deadline retires the session and releases input.
        let deadline = ContinuousClock.now + .seconds(1)
        var decision: KeyHandlingDecision
        repeat {
            try await Task.sleep(for: .milliseconds(20))
            decision = controller.handleKey(
                .character("d"),
                targetPID: getpid(),
                event: event
            )
        } while decision == .deferInput && ContinuousClock.now < deadline

        XCTAssertEqual(decision, .passThrough)
        XCTAssertGreaterThan(reads, 1)
        XCTAssertEqual(writes, [0])
    }

    func testCaretPollingStopsWhenFocusChanges() async throws {
        let field = SnapshotProbeField()
        let original = FieldSnapshotOutcome.available(
            text: "one two",
            selection: NSRange(location: 1, length: 0)
        )
        let firstPoll = XCTestExpectation(description: "First caret retry")
        let staleRead = XCTestExpectation(description: "Read after blur")
        staleRead.isInverted = true
        field.onReadSnapshot = { original }
        field.onSetSelection = { [unowned field] _, length in
            XCTAssertEqual(length, 0)
            field.onReadSnapshot = {
                firstPoll.fulfill()
                return original
            }
            return .finished(readback: original)
        }

        let controller = testController()
        try controller.focusChanged(to: field)
        let event = try XCTUnwrap(CGEvent(source: nil))

        let escape = controller.handleKey(
            .escape,
            targetPID: getpid(),
            event: event
        )

        XCTAssertEqual(escape, .consume)
        let first = await XCTWaiter.fulfillment(of: [firstPoll], timeout: 1)
        XCTAssertEqual(first, .completed)

        try controller.focusChanged(to: SnapshotProbeField())
        field.onReadSnapshot = {
            staleRead.fulfill()
            return original
        }

        let result = await XCTWaiter.fulfillment(of: [staleRead], timeout: 0.1)
        XCTAssertEqual(result, .completed)
    }

    func testDiscardReleasesInputBeforeReadingSnapshot() async throws {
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

        let update = try await testController().fulfillPlatformRequests(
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
        XCTAssertEqual(
            posted.event.getIntegerValueField(.keyboardEventKeycode),
            7
        )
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

    func testTypingYDuringXDeliveryDefersYThenPostsBothInOrder() async throws {
        let y = try XCTUnwrap(
            CGEvent(keyboardEventSource: nil, virtualKey: 16, keyDown: true)
        )
        var decision: KeyHandlingDecision?

        let posts = try await postsAfterDeferredX(switchFocus: false) {
            controller in
            decision = controller.handleKey(
                .character("y"),
                targetPID: getpid(),
                event: y
            )
        }

        XCTAssertEqual(decision, .deferInput)
        XCTAssertEqual(
            posts.map { $0.event.getIntegerValueField(.keyboardEventKeycode) },
            [7, 16]
        )
    }

    func testUnfocusedFieldRefusesXDeliveryAndDiscardsQueuedY() async throws {
        let controller = testController(postEvent: { _, _ in
            XCTFail("A retained event was posted after focus changed")
        })
        let adapter = SnapshotProbeField()
        let facts = try XCTUnwrap(adapter.readInputFacts())
        let session = try FieldSession()
        let original = FieldSessionController.FocusedField(
            adapter: adapter,
            session: session,
            facts: facts,
            processID: getpid()
        )
        var field = BridgeTestField(text: "one two")
        _ = try field.finishMotion(
            session.submitKey(.escape, facts: facts),
            in: session
        )
        let w = try session.submitKey(.character("w"), facts: facts)
        _ = try session.submitKey(.character("i"), facts: facts)
        let x = try session.submitKey(.character("x"), facts: facts)
        let delivery = try field.finishMotion(w, in: session)
        let y = try session.submitKey(.character("y"), facts: facts)
        XCTAssertEqual(y.decision, .deferInput)
        original.retainedEvents[x.inputId] = try XCTUnwrap(CGEvent(source: nil))
        original.retainedEvents[y.inputId] = try XCTUnwrap(CGEvent(source: nil))

        try controller.focusChanged(to: SnapshotProbeField())
        let update = try await controller.fulfillPlatformRequests(
            in: delivery,
            for: original
        )

        guard update.requests.count == 1,
            case .discardInputs(_, let discarded) = update.requests[0]
        else {
            return XCTFail(
                "Expected Rust to discard queued y after x was refused"
            )
        }
        XCTAssertEqual(discarded, [y.inputId])
        XCTAssertTrue(original.retainedEvents.isEmpty)
    }

    func testFocusChangeWhilePostingXStopsDeliveryBeforeY() async throws {
        let nextField = SnapshotProbeField()
        let y = try XCTUnwrap(
            CGEvent(keyboardEventSource: nil, virtualKey: 16, keyDown: true)
        )

        let posts = try await postsAfterDeferredX(
            switchFocus: false,
            queuedY: y
        ) { controller in
            do {
                try controller.focusChanged(to: nextField)
            } catch {
                XCTFail("Could not switch focus during delivery: \(error)")
            }
        }

        XCTAssertEqual(
            posts.map { $0.event.getIntegerValueField(.keyboardEventKeycode) },
            [7]
        )
        XCTAssertEqual(posts.map(\.pid), [getpid()])
    }

    private func postsAfterDeferredX(
        switchFocus: Bool,
        queuedY: CGEvent? = nil,
        onFirstPost: ((FieldSessionController) -> Void)? = nil
    ) async throws
        -> [(event: CGEvent, pid: pid_t)]
    {
        var posts: [(event: CGEvent, pid: pid_t)] = []
        var duringFirstPost: (() -> Void)?
        let controller = testController(postEvent: { event, pid in
            posts.append((event, pid))
            if posts.count == 1 { duringFirstPost?() }
        })
        duringFirstPost = { [unowned controller] in onFirstPost?(controller) }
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
        a.onSetSelection = { offset, length in
            XCTAssertEqual(length, 0)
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
        defer { a.onSetSelection = nil }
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
        if let queuedY {
            XCTAssertEqual(press(.character("y"), queuedY), .deferInput)
        }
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
        let controller = testController()
        try controller.focusChanged(to: AXFieldAdapter(element))
        XCTAssertEqual(
            controller.handleKey(.escape, targetPID: getpid(), event: event),
            .consume
        )
        try await waitForCaret(at: 0, in: editor)
        XCTAssertEqual(
            controller.handleKey(
                .character("f"),
                targetPID: getpid(),
                event: event
            ),
            .consume
        )

        try controller.focusChanged(to: AXFieldAdapter(element))

        XCTAssertEqual(
            controller.handleKey(
                .character("i"),
                targetPID: getpid(),
                event: event
            ),
            .consume
        )
        try await waitForCaret(at: 3, in: editor)
    }

    func testVisualEntrySelectsAnEmojiAndEscapeRestoresTheCaret()
        async throws
    {
        let field = try await testAXField(
            "a😀b",
            selection: NSRange(location: 3, length: 0)
        )
        let controller = testController()
        try controller.focusChanged(to: AXFieldAdapter(field.element))
        defer { try? controller.focusChanged(to: nil) }
        let event = try XCTUnwrap(CGEvent(source: nil))

        func press(_ key: FieldKey) -> KeyHandlingDecision {
            controller.handleKey(key, targetPID: getpid(), event: event)
        }

        XCTAssertEqual(press(.escape), .consume)
        try await waitForCaret(at: 1, in: field.editor)

        XCTAssertEqual(press(.character("v")), .consume)
        try await waitForSelection(
            NSRange(location: 1, length: 2),
            in: field.editor
        )

        XCTAssertEqual(press(.escape), .consume)
        try await waitForCaret(at: 1, in: field.editor)
        XCTAssertEqual(field.editor.string, "a😀b")
    }

    func testUnsupportedGShowsNoticeBelowNormalUntilNextKey() async throws {
        let field = try await testAXField(
            "one two",
            multiline: true,
            selection: NSRange(location: 1, length: 0)
        )
        let event = try XCTUnwrap(CGEvent(source: nil))
        let controller = testController()
        try controller.focusChanged(to: AXFieldAdapter(field.element))
        defer { try? controller.focusChanged(to: nil) }
        let visible = NSApp.windows.filter { $0.isVisible }

        func press(_ key: FieldKey) async {
            let decision = controller.handleKey(
                key,
                targetPID: getpid(),
                event: event
            )
            XCTAssertEqual(decision, .consume)
            await waitForQueuedKeyWork()
        }

        await press(.escape)
        let panel = try XCTUnwrap(
            NSApp.windows.first {
                $0 is NSPanel && $0.isVisible && !visible.contains($0)
            }
        )
        let normalFrame = panel.frame

        await press(.character("G"))

        XCTAssertTrue(panel.isVisible)
        XCTAssertGreaterThan(panel.frame.height, normalFrame.height)
        XCTAssertTrue(panel.ignoresMouseEvents)
        XCTAssertTrue(panel.childWindows?.isEmpty ?? true)

        await press(.character("d"))

        XCTAssertTrue(panel.isVisible)
        XCTAssertEqual(panel.frame, normalFrame)
    }

    func testSwitchingFieldsStartsTheNewFieldInInsertMode() async throws {
        let first = try await testAXField(
            "first",
            selection: NSRange(location: 1, length: 0)
        )
        let event = try XCTUnwrap(CGEvent(source: nil))
        let controller = testController()
        try controller.focusChanged(to: AXFieldAdapter(first.element))
        XCTAssertEqual(
            controller.handleKey(.escape, targetPID: getpid(), event: event),
            .consume
        )
        try await waitForCaret(at: 0, in: first.editor)

        let second = try await testAXField("second")
        try controller.focusChanged(to: AXFieldAdapter(second.element))

        XCTAssertEqual(
            controller.handleKey(
                .character("f"),
                targetPID: getpid(),
                event: event
            ),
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
        let controller = testController()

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
        let controller = testController()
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
            controller.handleKey(
                .character("x"),
                targetPID: getpid(),
                event: event
            ),
            .passThrough
        )
    }

    func testEscapePassesThroughAfterBlur() async throws {
        let field = try await testAXField("hello")
        let event = try XCTUnwrap(CGEvent(source: nil))
        let controller = testController()
        try controller.focusChanged(to: AXFieldAdapter(field.element))

        try controller.focusChanged(to: nil)

        XCTAssertEqual(
            controller.handleKey(.escape, targetPID: getpid(), event: event),
            .passThrough
        )
    }

    // MARK: - handleKey

    func testUndoAndCtrlRRoundTripAnEmojiDeletion() async throws {
        let (element, editor) = try await testAXField(
            "a😀bc",
            multiline: true,
            selection: NSRange(location: 3, length: 0)
        )
        editor.allowsUndo = true
        let undoManager = try XCTUnwrap(editor.undoManager)
        var undoEvents: [CGEventType] = []
        var redoEvents: [CGEventType] = []
        var restoredSelection: NSRange?
        let controller = testController { event, pid in
            XCTAssertEqual(pid, getpid())
            XCTAssertEqual(
                event.getIntegerValueField(.eventSourceUserData),
                manualEventMarker
            )
            let key = event.getIntegerValueField(.keyboardEventKeycode)
            switch key {
            case Int64(kVK_Delete):
                if event.type == .keyDown { editor.deleteBackward(nil) }
            case Int64(kVK_ANSI_Z) where event.flags.contains(.maskShift):
                XCTAssertEqual(event.flags, [.maskCommand, .maskShift])
                redoEvents.append(event.type)
                if event.type == .keyDown {
                    XCTAssertTrue(undoManager.canRedo)
                    undoManager.redo()
                }
            case Int64(kVK_ANSI_Z):
                XCTAssertEqual(event.flags, .maskCommand)
                undoEvents.append(event.type)
                if event.type == .keyDown {
                    XCTAssertTrue(undoManager.canUndo)
                    undoManager.undo()
                    restoredSelection = editor.selectedRange()
                }
            default:
                XCTFail("Unexpected key code \(key)")
            }
        }
        try controller.focusChanged(to: AXFieldAdapter(element))
        let event = try XCTUnwrap(CGEvent(source: nil))
        func press(_ key: FieldKey) -> KeyHandlingDecision {
            controller.handleKey(key, targetPID: getpid(), event: event)
        }

        XCTAssertEqual(press(.escape), .consume)
        try await waitForCaret(at: 1, in: editor)

        XCTAssertEqual(press(.character("x")), .consume)
        await waitForQueuedKeyWork()

        XCTAssertEqual(editor.string, "abc")

        XCTAssertEqual(press(.character("u")), .consume)
        await waitForQueuedKeyWork()

        XCTAssertEqual(undoEvents, [.keyDown, .keyUp])
        XCTAssertEqual(editor.string, "a😀bc")
        let restored = try XCTUnwrap(restoredSelection)
        XCTAssertEqual(
            editor.selectedRange(),
            NSRange(location: restored.location, length: 0)
        )

        // Let AppKit translate the physical key and Control flag.
        let tap = SessionKeyTap { key, modifiers, pid, event in
            controller.handleKey(
                key,
                modifiers: modifiers,
                targetPID: pid,
                event: event
            )
        }
        let ctrlR = try XCTUnwrap(
            CGEvent(
                keyboardEventSource: nil,
                virtualKey: CGKeyCode(kVK_ANSI_R),
                keyDown: true
            )
        )
        ctrlR.flags = .maskControl
        ctrlR.setIntegerValueField(
            .eventTargetUnixProcessID,
            value: Int64(getpid())
        )

        XCTAssertEqual(tap.handleEvent(ctrlR), .consume)
        await waitForQueuedKeyWork()

        XCTAssertEqual(redoEvents, [.keyDown, .keyUp])
        XCTAssertEqual(editor.string, "abc")
        XCTAssertEqual(editor.selectedRange(), NSRange(location: 1, length: 0))
        XCTAssertEqual(press(.character("i")), .consume)
        XCTAssertEqual(tap.handleEvent(ctrlR), .passThrough)
        XCTAssertEqual(press(.character("x")), .passThrough)
    }

    func testUndoCollapsesASelectionEvenWhenTextIsUnchanged() async throws {
        let field = SnapshotProbeField()
        let text = "😀abc"
        var selection = NSRange(location: 0, length: 0)
        field.onReadSnapshot = { .available(text: text, selection: selection) }
        field.onSetSelection = { offset, length in
            XCTAssertEqual(length, 0)
            selection = NSRange(location: Int(offset), length: 0)
            return .finished(
                readback: .available(text: text, selection: selection)
            )
        }
        let controller = testController { event, _ in
            if event.type == .keyDown {
                selection = NSRange(location: 2, length: 2)
            }
        }
        try controller.focusChanged(to: field)
        let event = try XCTUnwrap(CGEvent(source: nil))
        func press(_ key: FieldKey) -> KeyHandlingDecision {
            controller.handleKey(key, targetPID: getpid(), event: event)
        }

        XCTAssertEqual(press(.escape), .consume)
        await waitForQueuedKeyWork()

        XCTAssertEqual(press(.character("u")), .consume)
        await waitForQueuedKeyWork()

        XCTAssertEqual(selection, NSRange(location: 2, length: 0))
        XCTAssertEqual(press(.character("i")), .consume)
    }

    func testPostedCommandZPassesThroughTheKeyTapDuringUndo() async throws {
        let (element, editor) = try await testAXField(
            "ac",
            multiline: true,
            selection: NSRange(location: 1, length: 0)
        )
        var forwardedKeys = 0
        let tap = SessionKeyTap { _, modifiers, pid, _ in
            XCTAssertEqual(pid, getpid())
            XCTAssertEqual(modifiers, .meta)
            forwardedKeys += 1
            return .deferInput
        }
        func deliver(_ event: CGEvent, to pid: pid_t) -> KeyHandlingDecision {
            // Supply the target PID that macOS sets during delivery.
            event.setIntegerValueField(
                .eventTargetUnixProcessID,
                value: Int64(pid)
            )
            return tap.handleEvent(event)
        }

        let controller = testController { event, pid in
            XCTAssertEqual(deliver(event, to: pid), .passThrough)
            if event.type == .keyDown { editor.string = "abc" }
        }
        try controller.focusChanged(to: AXFieldAdapter(element))
        let event = try XCTUnwrap(CGEvent(source: nil))

        XCTAssertEqual(
            controller.handleKey(.escape, targetPID: getpid(), event: event),
            .consume
        )
        try await waitForCaret(at: 0, in: editor)

        let undo = controller.handleKey(
            .character("u"),
            targetPID: getpid(),
            event: event
        )
        await waitForQueuedKeyWork()

        XCTAssertEqual(undo, .consume)
        XCTAssertEqual(editor.string, "abc")
        XCTAssertEqual(forwardedKeys, 0)

        // A copy of the posted event would carry the same source metadata.
        let unmarked = try XCTUnwrap(
            CGEvent(
                keyboardEventSource: nil,
                virtualKey: CGKeyCode(kVK_ANSI_Z),
                keyDown: true
            )
        )
        unmarked.flags = .maskCommand

        XCTAssertEqual(deliver(unmarked, to: getpid()), .deferInput)
        XCTAssertEqual(forwardedKeys, 1)
    }

    func testEmptyUndoHistoryResumesQueuedMotion() async throws {
        let (element, editor) = try await testAXField(
            "one two",
            multiline: true,
            selection: NSRange(location: 1, length: 0)
        )
        var posts: [CGEventType] = []
        let controller = testController { event, _ in
            // An empty undo stack leaves both text and selection unchanged.
            posts.append(event.type)
        }
        try controller.focusChanged(to: AXFieldAdapter(element))
        let event = try XCTUnwrap(CGEvent(source: nil))
        func press(_ key: FieldKey) -> KeyHandlingDecision {
            controller.handleKey(key, targetPID: getpid(), event: event)
        }

        XCTAssertEqual(press(.escape), .consume)
        try await waitForCaret(at: 0, in: editor)

        XCTAssertEqual(press(.character("u")), .consume)
        XCTAssertEqual(press(.character("w")), .deferInput)
        try await waitForCaret(at: 4, in: editor)

        XCTAssertEqual(posts, [.keyDown, .keyUp])
        XCTAssertEqual(editor.string, "one two")
    }

    func testDeleteWordPostsOneBackspaceAndCompletesInNormalMode() async throws
    {
        let (element, editor) = try await testAXField(
            "one two",
            multiline: true,
            selection: NSRange(location: 1, length: 0)
        )
        var posts: [CGEventType] = []
        let controller = testController { event, pid in
            XCTAssertEqual(pid, getpid())
            XCTAssertEqual(
                event.getIntegerValueField(.keyboardEventKeycode),
                51
            )
            XCTAssertEqual(event.flags.rawValue, 0)
            posts.append(event.type)
            if event.type == .keyDown {
                XCTAssertEqual(
                    editor.selectedRange(),
                    NSRange(location: 0, length: 4)
                )
                editor.deleteBackward(nil)
            }
        }
        try controller.focusChanged(to: AXFieldAdapter(element))
        let event = try XCTUnwrap(CGEvent(source: nil))
        func press(_ key: FieldKey) -> KeyHandlingDecision {
            controller.handleKey(key, targetPID: getpid(), event: event)
        }

        XCTAssertEqual(press(.escape), .consume)
        try await waitForCaret(at: 0, in: editor)

        XCTAssertEqual(press(.character("d")), .consume)
        XCTAssertEqual(press(.character("w")), .consume)
        let deadline = ContinuousClock.now + .seconds(2)
        while posts.count < 2 && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(10))
        }

        XCTAssertEqual(posts, [.keyDown, .keyUp])
        XCTAssertEqual(editor.string, "two")
        XCTAssertEqual(editor.selectedRange(), NSRange(location: 0, length: 0))
        XCTAssertEqual(press(.character("i")), .consume)
        XCTAssertEqual(press(.character("x")), .passThrough)
    }

    func testFocusChangeBeforeDeletionReadbackSkipsClipboardAndQueuedPut()
        async throws
    {
        let (element, editor) = try await testAXField(
            "one two",
            multiline: true,
            selection: NSRange(location: 1, length: 0)
        )
        let nextField = SnapshotProbeField()
        let switched = XCTestExpectation(
            description: "Focus changed after Backspace"
        )
        var switchFocus: (() throws -> Void)?
        let controller = FieldSessionController(
            readClipboard: {
                XCTFail("The old session should discard the queued put")
                return nil
            },
            writeClipboard: { _ in
                XCTFail(
                    "An unverified deletion should leave the clipboard alone"
                )
                return false
            },
            postEvent: { event, _ in
                XCTAssertEqual(
                    event.getIntegerValueField(.keyboardEventKeycode),
                    Int64(kVK_Delete)
                )
                if event.type == .keyDown {
                    editor.deleteBackward(nil)
                } else {
                    do {
                        try switchFocus?()
                        switched.fulfill()
                    } catch {
                        XCTFail("Could not switch focus: \(error)")
                    }
                }
            }
        )
        switchFocus = { [unowned controller] in
            try controller.focusChanged(to: nextField)
        }
        try controller.focusChanged(to: AXFieldAdapter(element))
        let event = try XCTUnwrap(CGEvent(source: nil))
        func press(_ key: FieldKey) -> KeyHandlingDecision {
            controller.handleKey(key, targetPID: getpid(), event: event)
        }

        XCTAssertEqual(press(.escape), .consume)
        try await waitForCaret(at: 0, in: editor)

        XCTAssertEqual(press(.character("d")), .consume)
        XCTAssertEqual(press(.character("w")), .consume)
        XCTAssertEqual(press(.character("p")), .deferInput)
        let result = await XCTWaiter.fulfillment(of: [switched], timeout: 1)
        await waitForQueuedKeyWork()

        XCTAssertEqual(result, .completed)
        XCTAssertEqual(editor.string, "two")
        XCTAssertEqual(press(.character("x")), .passThrough)
    }

    func testDeleteWordWaitsForSelectionAfterStaleReadback() async throws {
        let field = SnapshotProbeField()
        let caret = NSRange(location: 0, length: 0)
        let word = NSRange(location: 0, length: 4)
        let original = FieldSnapshotOutcome.available(
            text: "one two",
            selection: caret
        )
        var selectionWrites = 0
        var selectionReads = 0
        var posts: [CGEventType] = []
        let deleted = XCTestExpectation(description: "Read back the deletion")

        field.onSetSelection = { start, length in
            if length == 0 { return .finished(readback: original) }
            XCTAssertEqual(start, 0)
            XCTAssertEqual(length, 4)
            selectionWrites += 1
            return .finished(readback: original)
        }
        field.onReadSnapshot = {
            guard selectionWrites > 0 else { return original }
            if !posts.isEmpty {
                deleted.fulfill()
                return .available(text: "two", selection: caret)
            }

            // The first retry still sees the old, collapsed caret.
            selectionReads += 1
            guard selectionReads > 1 else { return original }
            return .available(text: "one two", selection: word)
        }

        let controller = testController { event, _ in
            XCTAssertGreaterThan(
                selectionReads,
                1,
                "Backspace must wait for the requested selection"
            )
            XCTAssertEqual(
                event.getIntegerValueField(.keyboardEventKeycode),
                Int64(kVK_Delete)
            )
            posts.append(event.type)
        }
        try controller.focusChanged(to: field)
        let event = try XCTUnwrap(CGEvent(source: nil))
        func press(_ key: FieldKey) -> KeyHandlingDecision {
            controller.handleKey(key, targetPID: getpid(), event: event)
        }

        XCTAssertEqual(press(.escape), .consume)
        await waitForQueuedKeyWork()

        XCTAssertEqual(press(.character("d")), .consume)
        XCTAssertEqual(press(.character("w")), .consume)
        let result = await XCTWaiter.fulfillment(of: [deleted], timeout: 1)

        XCTAssertEqual(selectionWrites, 1)
        XCTAssertEqual(posts, [.keyDown, .keyUp])
        XCTAssertEqual(result, .completed, "Expected deletion readback")
        XCTAssertEqual(press(.character("i")), .consume)
    }

    func testDeleteWordWithCollapsedSelectionSkipsBackspaceAndRetiresSession()
        async throws
    {
        let field = SnapshotProbeField()
        let snapshot = FieldSnapshotOutcome.available(
            text: "one two",
            selection: NSRange(location: 0, length: 0)
        )
        var selectionAttempts = 0
        var selectionReads = 0
        field.onReadSnapshot = {
            if selectionAttempts > 0 { selectionReads += 1 }
            return snapshot
        }
        field.onSetSelection = { start, length in
            if length == 0 { return .finished(readback: snapshot) }
            selectionAttempts += 1
            XCTAssertEqual(start, 0)
            XCTAssertEqual(length, 4)
            return .finished(readback: snapshot)
        }
        let controller = testController { _, _ in
            XCTFail("Backspace requires a verified nonempty selection")
        }
        try controller.focusChanged(to: field)
        let event = try XCTUnwrap(CGEvent(source: nil))
        func press(_ key: FieldKey) -> KeyHandlingDecision {
            controller.handleKey(key, targetPID: getpid(), event: event)
        }

        XCTAssertEqual(press(.escape), .consume)
        await waitForQueuedKeyWork()

        XCTAssertEqual(press(.character("d")), .consume)
        XCTAssertEqual(press(.character("w")), .consume)

        // Input stays deferred until selection polling times out.
        let deadline = ContinuousClock.now + .seconds(1)
        var decision: KeyHandlingDecision
        repeat {
            try await Task.sleep(for: .milliseconds(20))
            decision = press(.character("w"))
        } while decision == .deferInput && ContinuousClock.now < deadline

        XCTAssertEqual(selectionAttempts, 1)
        XCTAssertGreaterThan(selectionReads, 0)
        XCTAssertEqual(decision, .passThrough)
    }

    func testEscapePassesThroughWithoutAFocusedField() throws {
        let event = try XCTUnwrap(CGEvent(source: nil))
        let controller = testController()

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
        let controller = testController()
        let fieldPID = getpid()
        let otherPID = getppid()
        try controller.focusChanged(to: AXFieldAdapter(element))

        XCTAssertEqual(
            controller.handleKey(.escape, targetPID: fieldPID, event: event),
            .consume
        )
        try await waitForCaret(at: 0, in: editor)
        XCTAssertEqual(
            controller.handleKey(
                .character("f"),
                targetPID: fieldPID,
                event: event
            ),
            .consume
        )

        XCTAssertEqual(
            controller.handleKey(
                .character("i"),
                targetPID: otherPID,
                event: event
            ),
            .passThrough
        )
        await waitForQueuedKeyWork()
        XCTAssertEqual(editor.selectedRange(), NSRange(location: 0, length: 0))

        XCTAssertEqual(
            controller.handleKey(
                .character("i"),
                targetPID: fieldPID,
                event: event
            ),
            .consume
        )
        try await waitForCaret(at: 3, in: editor)
    }

    func testControlEscapePassesThroughInInsertMode() async throws {
        let field = try await testAXField("hello")
        let event = try XCTUnwrap(CGEvent(source: nil))
        let controller = testController()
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
        let controller = testController()
        try controller.focusChanged(to: AXFieldAdapter(element))

        XCTAssertEqual(
            controller.handleKey(.escape, targetPID: getpid(), event: event),
            .consume
        )
        try await waitForCaret(at: 0, in: editor)

        XCTAssertEqual(
            controller.handleKey(
                .character("f"),
                targetPID: getpid(),
                event: event
            ),
            .consume
        )
        XCTAssertEqual(
            controller.handleKey(
                .character("i"),
                targetPID: getpid(),
                event: event
            ),
            .consume
        )
        try await waitForCaret(at: 3, in: editor)

        XCTAssertEqual(
            controller.handleKey(
                .character("i"),
                targetPID: getpid(),
                event: event
            ),
            .consume
        )
        XCTAssertEqual(
            controller.handleKey(
                .character("x"),
                targetPID: getpid(),
                event: event
            ),
            .passThrough
        )
        editor.insertText("x", replacementRange: editor.selectedRange())
        XCTAssertEqual(editor.string, "a😀xi")
    }
}

@MainActor
final class ReplacementTests: XCTestCase {
    func testOpenLineBelowCopiesIndentationAfterTheNewline() async throws {
        try await checkReplacement(
            in: "  cat\ndog",
            keys: "o",
            range: NSRange(location: 5, length: 0),
            payloads: ["\r", "  "],
            expectedText: "  cat\n  \ndog",
            expectedCaret: 8,
            entersInsert: true
        )
    }

    func testOpenLineAboveMovesBackBeforeTheNewline() async throws {
        try await checkReplacement(
            in: "\t cat",
            keys: "O",
            range: NSRange(location: 0, length: 0),
            payloads: ["\t", " \n"],
            expectedText: "\t \n\t cat",
            expectedCaret: 2,
            entersInsert: true
        )
    }

    func testPutUsesAnExternalCopyAfterALinewiseYank() async throws {
        try await checkReplacement(
            in: "abc",
            keys: "yyp",
            externalCopyBeforePut: "xy",
            range: NSRange(location: 2, length: 0),
            payloads: ["xy"],
            expectedText: "abxyc",
            expectedCaret: 3
        )
    }

    func testSingleLinePutPostsOnlyTextAndKeepsTheSessionActive() async throws {
        try await checkReplacement(
            in: "abc",
            isMultiline: false,
            keys: "yyp",
            range: NSRange(location: 2, length: 0),
            payloads: ["abc"],
            expectedText: "ababcc",
            expectedCaret: 4
        )
    }

    func testLinewisePutAtEOFLandsAfterIndentation() async throws {
        try await checkReplacement(
            in: "  cat",
            keys: "yyp",
            range: NSRange(location: 5, length: 0),
            payloads: ["\r", "  cat"],
            expectedText: "  cat\n  cat",
            expectedCaret: 8
        )
    }

    func testCountedLinewisePutBeforeInsertsBothLinesAtOnce() async throws {
        try await checkReplacement(
            in: "ab\ncd",
            keys: "yyj2P",
            range: NSRange(location: 3, length: 0),
            payloads: ["ab\nab\n"],
            expectedText: "ab\nab\nab\ncd",
            expectedCaret: 3
        )
    }

    func testCountedVisualPutSeparatesTheInsertedLines() async throws {
        try await checkReplacement(
            in: "cat\nabcd",
            keys: "yyjvl2p",
            range: NSRange(location: 5, length: 2),
            payloads: ["\r", "cat\ncat\n"],
            expectedText: "cat\na\ncat\ncat\nd",
            expectedCaret: 6
        )
    }

    func testPuttingAnEmptyLineInsertsJustTheSeparator() async throws {
        try await checkReplacement(
            in: "ab\n\ncd",
            keys: "jyyp",
            range: NSRange(location: 3, length: 0),
            payloads: ["\r"],
            expectedText: "ab\n\n\ncd",
            expectedCaret: 4
        )
    }

    func testLinewisePutSplitsLeadingBreaksAndTabsBeforeText() async throws {
        try await checkReplacement(
            in: "ab\n\n\tcat",
            keys: "j2yyp",
            range: NSRange(location: 3, length: 0),
            payloads: ["\r", "\r", "\t", "cat"],
            expectedText: "ab\n\n\n\tcat\n\tcat",
            expectedCaret: 4
        )
    }

    func testPutAfterInsertsTheYankAfterTheWholeGrapheme() async throws {
        try await checkReplacement(
            in: "(cat)😀",
            keys: "yiw$p",
            range: NSRange(location: 7, length: 0),
            payloads: ["cat"],
            expectedText: "(cat)😀cat",
            expectedCaret: 9
        )
    }

    func testVisualPutLeavesDisplacedTextForTheNextPut() async throws {
        try await checkReplacement(
            in: "(cat)xy",
            keys: "yiw$vhpp",
            range: NSRange(location: 5, length: 2),
            payloads: ["cat", "xy"],
            expectedText: "(cat)catxy",
            expectedCaret: 9
        )
    }

    func testVisualUppercasePutKeepsTheYankForTheNextPut() async throws {
        try await checkReplacement(
            in: "(cat)xy",
            keys: "yiw$vhPp",
            range: NSRange(location: 5, length: 2),
            payloads: ["cat", "cat"],
            expectedText: "(cat)catcat",
            expectedCaret: 10
        )
    }

    func testCountedPutBeforeInsertsBothCopiesInOneEventPair() async throws {
        try await checkReplacement(
            in: "(cat)!",
            keys: "yiw$2P",
            range: NSRange(location: 5, length: 0),
            payloads: ["catcat"],
            expectedText: "(cat)catcat!",
            expectedCaret: 10
        )
    }

    func testMultilinePutPreservesCRLFAndLandsOnTheFirstInsertedCharacter()
        async throws
    {
        try await checkReplacement(
            in: "ab\r\ncd ef",
            keys: "y2wp",
            range: NSRange(location: 2, length: 0),
            payloads: ["b\r\ncd "],
            expectedText: "abb\r\ncd \r\ncd ef",
            expectedCaret: 2
        )
    }

    func testCountedEmojiReplacementLandsOnTheLastEmoji() async throws {
        try await checkReplacement(
            in: "abc!",
            keys: "2r😀",
            range: NSRange(location: 1, length: 2),
            payloads: ["😀😀"],
            expectedText: "a😀😀!",
            expectedCaret: 3
        )
    }

    func testVisualReplacementPreservesCRLFAndReturnsToSelectionStart()
        async throws
    {
        try await checkReplacement(
            in: "one\r\ntwo",
            keys: "vjrx",
            range: NSRange(location: 1, length: 6),
            payloads: ["xx\r\nxx"],
            expectedText: "oxx\r\nxxo",
            expectedCaret: 1
        )
    }

    func testIdenticalReplacementFinishesWhenTheSelectionCollapses()
        async throws
    {
        try await checkReplacement(
            in: "abc",
            keys: "rb",
            range: NSRange(location: 1, length: 1),
            payloads: ["b"],
            expectedText: "abc",
            expectedCaret: 1
        )
    }

    private func checkReplacement(
        in original: String,
        isMultiline: Bool = true,
        keys: String,
        externalCopyBeforePut: String? = nil,
        range: NSRange,
        payloads: [String],
        expectedText: String,
        expectedCaret: Int,
        entersInsert: Bool = false
    ) async throws {
        let field = SnapshotProbeField()
        field.isMultiline = isMultiline

        // Let AppKit interpret the events. Splicing their payloads into a
        // string would hide dropped text after a leading newline or tab.
        let editor = NSTextView(
            frame: NSRect(x: 0, y: 0, width: 400, height: 200)
        )
        editor.isRichText = false
        editor.string = original

        // Escape moves the insertion point back to UTF-16 offset 1.
        editor.setSelectedRange(NSRange(location: 2, length: 0))
        var posts: [CGEventType] = []

        func snapshot() -> FieldSnapshotOutcome {
            .available(text: editor.string, selection: editor.selectedRange())
        }

        field.onReadSnapshot = snapshot
        field.onSetSelection = { start, length in
            editor.setSelectedRange(
                NSRange(location: Int(start), length: Int(length))
            )
            return .finished(readback: snapshot())
        }

        let clipboard = TestClipboard()
        let controller = testController(clipboard: clipboard) { event, pid in
            XCTAssertEqual(pid, getpid())

            let index = posts.count / 2
            guard index < payloads.count else {
                return XCTFail("Unexpected extra replacement event")
            }

            let expected = payloads[index]
            let flags: CGEventFlags = expected == "\t" ? .maskAlternate : []
            XCTAssertEqual(event.flags, flags)
            XCTAssertEqual(
                event.getIntegerValueField(.eventSourceUserData),
                manualEventMarker
            )
            if posts.isEmpty { XCTAssertEqual(editor.selectedRange(), range) }
            posts.append(event.type)

            var count = 0
            var units = [UInt16](
                repeating: 0,
                count: expected.utf16.count + 1
            )
            event.keyboardGetUnicodeString(
                maxStringLength: units.count,
                actualStringLength: &count,
                unicodeString: &units
            )
            XCTAssertEqual(Array(units.prefix(count)), Array(expected.utf16))

            guard event.type == .keyDown else { return }
            guard let key = NSEvent(cgEvent: event) else {
                return XCTFail("Could not convert replacement event")
            }
            editor.keyDown(with: key)
        }
        try controller.focusChanged(to: field)
        let event = try XCTUnwrap(CGEvent(source: nil))
        func press(_ key: FieldKey) -> KeyHandlingDecision {
            controller.handleKey(key, targetPID: getpid(), event: event)
        }

        XCTAssertEqual(press(.escape), .consume)
        await waitForQueuedKeyWork()
        for key in keys.unicodeScalars {
            if let externalCopyBeforePut, key == "p" || key == "P" {
                clipboard.text = externalCopyBeforePut
            }

            XCTAssertEqual(press(.character(key)), .consume)
            await waitForQueuedKeyWork()
        }

        XCTAssertEqual(posts, payloads.flatMap { _ in [.keyDown, .keyUp] })
        XCTAssertEqual(editor.string, expectedText)
        XCTAssertEqual(
            editor.selectedRange(),
            NSRange(location: expectedCaret, length: 0)
        )

        if !entersInsert {
            XCTAssertEqual(press(.character("i")), .consume)
        }
        XCTAssertEqual(press(.character("x")), .passThrough)
        XCTAssertEqual(press(.escape), .consume)
        await waitForQueuedKeyWork()
    }

    func testWrongSelectionSkipsReplacementAndRetiresTheSession() async throws {
        let field = SnapshotProbeField()
        let caret = FieldSnapshotOutcome.available(
            text: "abc",
            selection: NSRange(location: 0, length: 0)
        )
        let wrongRange = FieldSnapshotOutcome.available(
            text: "abc",
            selection: NSRange(location: 1, length: 1)
        )
        var attempts = 0
        field.onReadSnapshot = { attempts == 0 ? caret : wrongRange }
        field.onSetSelection = { start, length in
            if length == 0 { return .finished(readback: caret) }
            XCTAssertEqual(start, 0)
            XCTAssertEqual(length, 1)
            attempts += 1
            return .finished(readback: wrongRange)
        }
        let controller = testController { _, _ in
            XCTFail(
                "A mismatched selection must never receive replacement text"
            )
        }
        try controller.focusChanged(to: field)
        let event = try XCTUnwrap(CGEvent(source: nil))
        func press(_ key: FieldKey) -> KeyHandlingDecision {
            controller.handleKey(key, targetPID: getpid(), event: event)
        }

        XCTAssertEqual(press(.escape), .consume)
        await waitForQueuedKeyWork()
        XCTAssertEqual(press(.character("r")), .consume)
        XCTAssertEqual(press(.character("x")), .consume)

        let deadline = ContinuousClock.now + .seconds(1)
        var decision: KeyHandlingDecision
        repeat {
            try await Task.sleep(for: .milliseconds(20))
            decision = press(.character("w"))
        } while decision == .deferInput && ContinuousClock.now < deadline

        XCTAssertEqual(attempts, 1)
        XCTAssertEqual(decision, .passThrough)
    }
}

private final class SnapshotProbeField: FieldAdapter {
    var isMultiline = true
    var onReadSnapshot: () -> FieldSnapshotOutcome = { .acquisitionFailed }
    var onSetSelection: ((UInt64, UInt64) -> SelectionChangeOutcome)?

    func readSnapshot() -> FieldSnapshotOutcome { onReadSnapshot() }

    func readInputFacts() -> FieldInputFacts? {
        FieldInputFacts(
            canReadTextAndSelection: true,
            canSetSelection: true,
            isPassword: false,
            composition: .inactive,
            isMultiline: isMultiline,
        )
    }

    func setSelection(
        atUTF16Start start: UInt64,
        withUTF16Length length: UInt64
    ) -> SelectionChangeOutcome {
        if let onSetSelection { return onSetSelection(start, length) }
        XCTFail("Unexpected selection change")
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
    try await waitForSelection(
        NSRange(location: offset, length: 0),
        in: editor,
        file: file,
        line: line
    )
}

@MainActor
private func waitForSelection(
    _ expected: NSRange,
    in editor: NSTextView,
    file: StaticString = #filePath,
    line: UInt = #line
) async throws {
    let deadline = ContinuousClock.now + .seconds(2)
    while editor.selectedRange() != expected && ContinuousClock.now < deadline {
        try await Task.sleep(for: .milliseconds(10))
    }
    XCTAssertEqual(editor.selectedRange(), expected, file: file, line: line)
}
