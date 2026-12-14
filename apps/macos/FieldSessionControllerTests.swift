import AppKit
import Carbon.HIToolbox
import XCTest

@testable import VimUniversalBridge

@MainActor
final class FieldSessionControllerTests: XCTestCase {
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

        let update = try await FieldSessionController().fulfillPlatformRequests(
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

    func testTypingYDuringXDeliveryDefersYThenPostsBothInOrder() async throws {
        let y = try XCTUnwrap(
            CGEvent(keyboardEventSource: nil, virtualKey: 16, keyDown: true)
        )
        var decision: KeyHandlingDecision?

        let posts = try await postsAfterDeferredX(switchFocus: false) { controller in
            decision = controller.handleKey(.character("y"), targetPID: getpid(), event: y)
        }

        XCTAssertEqual(decision, .deferInput)
        XCTAssertEqual(posts.map { $0.event.getIntegerValueField(.keyboardEventKeycode) }, [7, 16])
    }

    func testUnfocusedFieldRefusesXDeliveryAndDiscardsQueuedY() async throws {
        let controller = FieldSessionController(postEvent: { _, _ in
            XCTFail("A retained event was posted after focus changed")
        })
        let adapter = SnapshotProbeField()
        let facts = try XCTUnwrap(adapter.readInputFacts())
        let session = try FieldSession()
        let original = FieldSessionController.FocusedField(
            adapter: adapter, session: session, facts: facts, processID: getpid()
        )
        var field = BridgeTestField(text: "one two")
        _ = try field.finishMotion(session.submitKey(.escape, facts: facts), in: session)
        let w = try session.submitKey(.character("w"), facts: facts)
        _ = try session.submitKey(.character("i"), facts: facts)
        let x = try session.submitKey(.character("x"), facts: facts)
        let delivery = try field.finishMotion(w, in: session)
        let y = try session.submitKey(.character("y"), facts: facts)
        XCTAssertEqual(y.decision, .deferInput)
        original.retainedEvents[x.inputId] = try XCTUnwrap(CGEvent(source: nil))
        original.retainedEvents[y.inputId] = try XCTUnwrap(CGEvent(source: nil))

        try controller.focusChanged(to: SnapshotProbeField())
        let update = try await controller.fulfillPlatformRequests(in: delivery, for: original)

        guard update.requests.count == 1,
            case .discardInputs(_, let discarded) = update.requests[0]
        else { return XCTFail("Expected Rust to discard queued y after x was refused") }
        XCTAssertEqual(discarded, [y.inputId])
        XCTAssertTrue(original.retainedEvents.isEmpty)
    }

    func testFocusChangeWhilePostingXStopsDeliveryBeforeY() async throws {
        let nextField = SnapshotProbeField()
        let y = try XCTUnwrap(
            CGEvent(keyboardEventSource: nil, virtualKey: 16, keyDown: true)
        )

        let posts = try await postsAfterDeferredX(switchFocus: false, queuedY: y) { controller in
            do {
                try controller.focusChanged(to: nextField)
            } catch {
                XCTFail("Could not switch focus during delivery: \(error)")
            }
        }

        XCTAssertEqual(posts.map { $0.event.getIntegerValueField(.keyboardEventKeycode) }, [7])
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
        let controller = FieldSessionController(postEvent: { event, pid in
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

    func testBlockCursorFollowsNormalModeAndHidesOnInsertAndBlur() async throws {
        let (element, editor) = try await testAXField(
            "six two",
            multiline: true,
            selection: NSRange(location: 2, length: 0)
        )
        editor.window?.center()
        let event = try XCTUnwrap(CGEvent(source: nil))
        let existingWindows = Set(NSApp.windows)
        let controller = FieldSessionController()
        try controller.focusChanged(to: AXFieldAdapter(element))

        func press(_ key: FieldKey) {
            let decision = controller.handleKey(
                key, targetPID: getpid(), event: event
            )
            XCTAssertEqual(decision, .consume)
        }

        func cursor(over index: Int) async throws -> NSWindow {
            let rect = editor.firstRect(
                forCharacterRange: NSRange(location: index, length: 1),
                actualRange: nil
            )
            let point = NSPoint(x: rect.midX, y: rect.midY)
            let deadline = ContinuousClock.now + .seconds(1)
            while ContinuousClock.now < deadline {
                if let panel = NSApp.windows.first(where: {
                    !existingWindows.contains($0) && $0.isVisible
                        && $0.frame.contains(point)
                }) {
                    return panel
                }
                try await Task.sleep(for: .milliseconds(10))
            }
            return try XCTUnwrap(nil, "Missing block over \(index)")
        }

        press(.escape)
        let panel = try await cursor(over: 1)

        let narrowLetter = editor.firstRect(
            forCharacterRange: NSRange(location: 1, length: 1),
            actualRange: nil
        )
        XCTAssertEqual(panel.frame.width, narrowLetter.integral.width)
        XCTAssertTrue(panel.ignoresMouseEvents)
        XCTAssertFalse(panel.isKeyWindow)

        press(.character("w"))
        let moved = try await cursor(over: 4)

        XCTAssertTrue(panel === moved)

        press(.character("i"))
        await waitForQueuedKeyWork()

        XCTAssertFalse(panel.isVisible)

        press(.escape)
        _ = try await cursor(over: 3)
        try controller.focusChanged(to: nil)

        XCTAssertFalse(panel.isVisible)
    }

    func testUndoAfterXRestoresAnEmojiAndUsesAppKitsCaret() async throws {
        let (element, editor) = try await testAXField(
            "a😀bc",
            multiline: true,
            selection: NSRange(location: 3, length: 0)
        )
        editor.allowsUndo = true
        let undoManager = try XCTUnwrap(editor.undoManager)
        var undoEvents: [CGEventType] = []
        var restoredSelection: NSRange?
        let controller = FieldSessionController { event, pid in
            XCTAssertEqual(pid, getpid())
            XCTAssertEqual(
                event.getIntegerValueField(.eventSourceUserData),
                manualEventMarker
            )
            let key = event.getIntegerValueField(.keyboardEventKeycode)
            switch key {
            case Int64(kVK_Delete):
                if event.type == .keyDown { editor.deleteBackward(nil) }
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
        XCTAssertEqual(press(.character("i")), .consume)
        XCTAssertEqual(press(.character("x")), .passThrough)
    }

    func testUndoCollapsesASelectionEvenWhenTextIsUnchanged() async throws {
        let field = SnapshotProbeField()
        let text = "😀abc"
        var selection = NSRange(location: 0, length: 0)
        field.onReadSnapshot = { .available(text: text, selection: selection) }
        field.onSetCaret = { offset in
            selection = NSRange(location: Int(offset), length: 0)
            return .finished(
                readback: .available(text: text, selection: selection)
            )
        }
        let controller = FieldSessionController { event, _ in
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

        let controller = FieldSessionController { event, pid in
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
        let controller = FieldSessionController { event, _ in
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

    func testDeleteWordPostsOneBackspaceAndCompletesInNormalMode() async throws {
        let (element, editor) = try await testAXField(
            "one two", multiline: true, selection: NSRange(location: 1, length: 0)
        )
        var posts: [CGEventType] = []
        let controller = FieldSessionController { event, pid in
            XCTAssertEqual(pid, getpid())
            XCTAssertEqual(event.getIntegerValueField(.keyboardEventKeycode), 51)
            XCTAssertEqual(event.flags.rawValue, 0)
            posts.append(event.type)
            if event.type == .keyDown {
                XCTAssertEqual(editor.selectedRange(), NSRange(location: 0, length: 4))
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

    func testDeleteWordWithCollapsedSelectionSkipsBackspaceAndRetiresSession() async throws {
        let field = SnapshotProbeField()
        let snapshot = FieldSnapshotOutcome.available(
            text: "one two", selection: NSRange(location: 0, length: 0)
        )
        field.onReadSnapshot = { snapshot }
        field.onSetCaret = { _ in .finished(readback: snapshot) }
        var selectionAttempts = 0
        field.onSetSelection = { start, length in
            selectionAttempts += 1
            XCTAssertEqual(start, 0)
            XCTAssertEqual(length, 4)
            return .finished(readback: snapshot)
        }
        let controller = FieldSessionController { _, _ in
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
        let deadline = ContinuousClock.now + .seconds(2)
        while selectionAttempts == 0 && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(10))
        }

        XCTAssertEqual(selectionAttempts, 1)
        XCTAssertEqual(press(.character("w")), .passThrough)
    }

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
    var onSetSelection: ((UInt64, UInt64) -> CaretChangeOutcome)?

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

    func setSelection(
        atUTF16Start start: UInt64,
        withUTF16Length length: UInt64
    ) -> CaretChangeOutcome {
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
    let expected = NSRange(location: offset, length: 0)
    let deadline = ContinuousClock.now + .seconds(2)
    while editor.selectedRange() != expected && ContinuousClock.now < deadline {
        try await Task.sleep(for: .milliseconds(10))
    }
    XCTAssertEqual(editor.selectedRange(), expected, file: file, line: line)
}
