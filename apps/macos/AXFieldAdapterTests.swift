import AppKit
import XCTest

@testable import VimUniversalBridge

final class AXFieldAdapterTests: XCTestCase {
    // MARK: - representsSameField

    func testSameFieldConsideredEqual() async throws {
        let field = try await testAXField("a😀i")
        let adapter = AXFieldAdapter(field.element)

        XCTAssertTrue(
            adapter.representsSameField(as: AXFieldAdapter(field.element))
        )
    }

    func testDifferentFieldConsideredNotEqual() async throws {
        let field = try await testAXField("a😀i")
        let field2 = try await testAXField("other")
        let adapter = AXFieldAdapter(field.element)

        XCTAssertFalse(
            adapter.representsSameField(as: AXFieldAdapter(field2.element))
        )
    }

    // MARK: - readVisibleBounds

    func testVisibleFieldReturnsItsFrameInAppKitScreenCoordinates() async throws
    {
        let field = try await testAXField("Visible", multiline: true)
        let expected = try await MainActor.run {
            let view = field.editor
            let window = try XCTUnwrap(view.window)
            window.center()
            return window.convertToScreen(view.convert(view.bounds, to: nil))
        }

        XCTAssertEqual(
            AXFieldAdapter(field.element).readVisibleBounds(),
            expected
        )
    }

    @MainActor
    func testTextAreaBoundsIncludeItsVerticalScroller() async throws {
        let field = try await testAXField("Scrollable", multiline: true)
        let window = try XCTUnwrap(field.editor.window)
        let content = try XCTUnwrap(window.contentView)
        window.center()

        let scroll = NSScrollView(frame: NSRect(x: 10, y: 10, width: 160, height: 40))
        scroll.scrollerStyle = .legacy
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = false
        content.addSubview(scroll)
        scroll.documentView = field.editor
        scroll.tile()
        field.editor.setFrameSize(NSSize(width: scroll.contentSize.width, height: 100))
        content.layoutSubtreeIfNeeded()

        XCTAssertLessThan(field.editor.frame.width, scroll.bounds.width)
        let expected = window.convertToScreen(scroll.convert(scroll.bounds, to: nil))
        let actual = try XCTUnwrap(AXFieldAdapter(field.element).readVisibleBounds())

        XCTAssertEqual(actual.minX, expected.minX)
        XCTAssertEqual(actual.maxX, expected.maxX)
    }

    func testScrollAreaClipsTheFieldToItsVisiblePortion() async throws {
        let field = try await testAXField("Partly visible", multiline: true)
        let expected = try await Self.placeInScrollArea(
            field.editor,
            fieldX: 80
        )
        XCTAssertEqual(expected.width, 20)

        XCTAssertEqual(
            AXFieldAdapter(field.element).readVisibleBounds(),
            expected
        )
    }

    func testFieldOutsideScrollAreaHasNoVisibleBounds() async throws {
        let field = try await testAXField("Clipped", multiline: true)
        let visible = try await Self.placeInScrollArea(
            field.editor,
            fieldX: 120
        )
        XCTAssertTrue(visible.isEmpty)

        XCTAssertNil(AXFieldAdapter(field.element).readVisibleBounds())
    }

    func testDetachedFieldHasNoVisibleBounds() async throws {
        let field = try await testAXField("Detached", multiline: true)
        await field.editor.removeFromSuperview()

        XCTAssertNil(AXFieldAdapter(field.element).readVisibleBounds())
    }

    @MainActor
    private static func placeInScrollArea(_ view: NSTextView, fieldX: CGFloat)
        throws -> CGRect
    {
        let window = try XCTUnwrap(view.window)
        let content = try XCTUnwrap(window.contentView)
        window.center()

        let scroll = NSScrollView(
            frame: NSRect(x: 10, y: 10, width: 100, height: 40)
        )
        let document = NSView(frame: NSRect(x: 0, y: 0, width: 240, height: 40))
        document.setAccessibilityElement(true)
        document.setAccessibilityRole(.group)
        content.addSubview(scroll)
        scroll.documentView = document
        view.isHorizontallyResizable = false
        view.isVerticallyResizable = false
        document.addSubview(view)
        view.setFrameSize(NSSize(width: 60, height: 24))
        view.setFrameOrigin(NSPoint(x: fieldX, y: 5))
        scroll.contentView.scroll(to: .zero)
        content.layoutSubtreeIfNeeded()

        let visible = view.bounds.intersection(view.visibleRect)
        guard !visible.isEmpty else { return .null }
        return window.convertToScreen(view.convert(visible, to: nil))
    }

    // MARK: - setSelection

    func testSetSelectionSelectsAnEmojiInUTF16() async throws {
        let field = try await testAXField(
            "a😀b",
            selection: NSRange(location: 0, length: 0)
        )
        let adapter = AXFieldAdapter(field.element)
        let emoji = NSRange(location: 1, length: 2)

        let outcome = adapter.setSelection(atUTF16Start: 1, withUTF16Length: 2)

        guard case .finished(let readback) = outcome else {
            return XCTFail("Expected a finished selection change")
        }
        assertSnapshot(readback, text: "a😀b", selection: emoji)
        let actualSelection = await field.editor.selectedRange()
        XCTAssertEqual(actualSelection, emoji)
    }

    func testSetSelectionCollapsesSelectionAfterEmoji() async throws {
        let field = try await testAXField(
            "a😀b",
            selection: NSRange(location: 0, length: 1)
        )
        let adapter = AXFieldAdapter(field.element)
        let expectedCaret = NSRange(location: 3, length: 0)

        let outcome = adapter.setSelection(atUTF16Start: 3, withUTF16Length: 0)

        guard case .finished(let readback) = outcome else {
            return XCTFail("Expected a finished selection change")
        }
        assertSnapshot(readback, text: "a😀b", selection: expectedCaret)
        let actualSelection = await field.editor.selectedRange()
        XCTAssertEqual(actualSelection, expectedCaret)
    }

    func testSetSelectionRefusesUnrepresentableRangesAndPreservesSelection()
        async throws
    {
        let selection = NSRange(location: 1, length: 2)
        let field = try await testAXField("word", selection: selection)
        let adapter = AXFieldAdapter(field.element)

        for (start, length) in [
            (UInt64.max, 0), (0, UInt64.max), (UInt64(Int.max), 1),
        ] {
            let outcome = adapter.setSelection(
                atUTF16Start: start,
                withUTF16Length: length
            )

            guard case .refusedBeforeChange = outcome else {
                return XCTFail(
                    "Expected the range to be refused before changing the field"
                )
            }
        }
        let actualSelection = await field.editor.selectedRange()
        XCTAssertEqual(actualSelection, selection)
    }

    // MARK: - readSnapshot

    func testSnapshotIncludesTheWholeFieldWhenOneEmojiIsSelected() async throws
    {
        let emoji = NSRange(location: 1, length: 2)
        let field = try await testAXField("a😀b", selection: emoji)

        let snapshot = AXFieldAdapter(field.element).readSnapshot()

        assertSnapshot(snapshot, text: "a😀b", selection: emoji)
    }

    func testSnapshotPreservesTheCaretOnTheSecondLine() async throws {
        let caret = NSRange(location: 3, length: 0)
        let field = try await testAXField(
            "😀\nabc",
            multiline: true,
            selection: caret
        )

        let snapshot = AXFieldAdapter(field.element).readSnapshot()

        assertSnapshot(snapshot, text: "😀\nabc", selection: caret)
    }

    func testEmptyFieldStillHasAnAvailableSnapshot() async throws {
        let field = try await testAXField("")

        let snapshot = AXFieldAdapter(field.element).readSnapshot()

        assertSnapshot(
            snapshot,
            text: "",
            selection: NSRange(location: 0, length: 0)
        )
    }

    func testSnapshotRefusesSecureTextField() async throws {
        let field = try await testAXField("sample password", secure: true)

        let snapshot = AXFieldAdapter(field.element).readSnapshot()

        guard case .acquisitionFailed = snapshot else {
            return XCTFail(
                "Expected snapshot acquisition to fail for a secure field"
            )
        }
    }

    private func assertSnapshot(
        _ snapshot: FieldSnapshotOutcome,
        text: String,
        selection: NSRange,
        file: StaticString = #filePath,
        line: UInt = #line
    ) {
        guard case .available(let actualText, let actualSelection) = snapshot
        else {
            return XCTFail(
                "Expected an available snapshot, got \(snapshot)",
                file: file,
                line: line
            )
        }
        XCTAssertEqual(actualText, text, file: file, line: line)
        XCTAssertEqual(actualSelection, selection, file: file, line: line)
    }

    // MARK: - readInputFacts

    func testReadInputFactsForEditableTextField() async throws {
        let field = try await testAXField("a😀i")
        let adapter = AXFieldAdapter(field.element)

        let facts = try XCTUnwrap(adapter.readInputFacts())

        XCTAssertTrue(facts.canReadTextAndSelection)
        XCTAssertTrue(facts.canSetSelection)
        XCTAssertFalse(facts.isPassword)
        XCTAssertFalse(facts.isMultiline)
        XCTAssertEqual(facts.composition, .unknown)
    }

    func testEmptyTextAreaSupportsMultipleLines() async throws {
        let field = try await testAXField("", multiline: true)
        let adapter = AXFieldAdapter(field.element)

        let facts = try XCTUnwrap(adapter.readInputFacts())

        XCTAssertTrue(facts.isMultiline)
    }

    func testSecureTextFieldReportsSingleLine() async throws {
        let field = try await testAXField("sample password", secure: true)
        let adapter = AXFieldAdapter(field.element)

        let facts = try XCTUnwrap(adapter.readInputFacts())

        XCTAssertTrue(facts.isPassword)
        XCTAssertFalse(facts.isMultiline)
    }

    func testSingleLineFieldReportsUnknownEvenWhileEditorHasMarkedText()
        async throws
    {
        try await checkComposition(
            multiline: false,
            marked: .unknown,
            unmarked: .unknown
        )
    }

    func testTextAreaTracksMarkedText() async throws {
        try await checkComposition(
            multiline: true,
            marked: .active,
            unmarked: .inactive
        )
    }

    private func checkComposition(
        multiline: Bool,
        marked: CompositionState,
        unmarked: CompositionState
    ) async throws {
        let (element, editor) = try await testAXField("", multiline: multiline)
        let adapter = AXFieldAdapter(element)

        await MainActor.run {
            editor.setMarkedText(
                "か",
                selectedRange: NSRange(location: 1, length: 0),
                replacementRange: NSRange(location: 0, length: 0)
            )
            XCTAssertTrue(editor.hasMarkedText())
        }

        let composing = try XCTUnwrap(adapter.readInputFacts())
        XCTAssertEqual(composing.composition, marked)

        await MainActor.run {
            editor.unmarkText()
            XCTAssertFalse(editor.hasMarkedText())
        }

        let committed = try XCTUnwrap(adapter.readInputFacts())
        XCTAssertEqual(committed.composition, unmarked)
    }
}
