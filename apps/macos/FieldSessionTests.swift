import VimUniversalCoreFFI
import XCTest

@testable import VimUniversalBridge

private func supportedFieldFacts(
    composition: CompositionState = .inactive,
    isMultiline: Bool = true
) -> FieldInputFacts {
    FieldInputFacts(
        canReadTextAndSelection: true,
        canSetSelection: true,
        isPassword: false,
        composition: composition,
        isMultiline: isMultiline,
    )
}

struct BridgeTestField {
    var text: String
    var caret = 0

    enum MotionSetupError: Error { case expectedSnapshot, expectedCaret }

    mutating func finishMotion(
        _ response: FieldKeyResponse,
        in session: FieldSession
    ) throws
        -> FieldSessionUpdate
    {
        XCTAssertEqual(response.update.requests.count, 1)
        let snapshot = try XCTUnwrap(response.update.requests.first)
        guard
            case .readFieldSnapshot(let sessionId, let operationId) =
                snapshot
        else {
            throw MotionSetupError.expectedSnapshot
        }
        let planned = try session.replyToSnapshot(
            sessionId: sessionId,
            operationId: operationId,
            outcome: .available(
                text: text,
                selection: NSRange(location: caret, length: 0)
            )
        )
        XCTAssertEqual(planned.requests.count, 1)
        let move = try XCTUnwrap(planned.requests.first)
        guard
            case .setSelection(let target, let operation, let offset, 0) = move
        else {
            throw MotionSetupError.expectedCaret
        }
        caret = Int(offset)
        return try session.replyToSelectionChange(
            sessionId: target,
            operationId: operation,
            outcome: .finished(
                readback: .available(
                    text: text,
                    selection: NSRange(location: caret, length: 0)
                )
            )
        )
    }
}

final class FieldSessionTests: XCTestCase {
    func testMultilineCapabilityEncodesBothABIBooleanValues() {
        let singleLine = supportedFieldFacts(isMultiline: false)
        let multiline = supportedFieldFacts(isMultiline: true)

        XCTAssertEqual(singleLine.ffiFacts().is_multiline, 0)
        XCTAssertEqual(multiline.ffiFacts().is_multiline, 1)
    }

    func testYankHighlightsTheUTF16RangeAndWritesTheClipboard() throws {
        let session = try FieldSession()
        let facts = supportedFieldFacts()
        var field = BridgeTestField(text: "a😀b", caret: 3)
        _ = try field.finishMotion(
            session.submitKey(.escape, facts: facts),
            in: session
        )

        _ = try session.submitKey(.character("y"), facts: facts)
        let motion = try session.submitKey(.character("l"), facts: facts)
        guard
            case .readFieldSnapshot(let sessionId, let operationId)? =
                motion.update.requests.first
        else { return XCTFail("Expected a snapshot request") }

        let update = try session.replyToSnapshot(
            sessionId: sessionId,
            operationId: operationId,
            outcome: .available(
                text: field.text,
                selection: NSRange(location: field.caret, length: 0)
            )
        )

        XCTAssertEqual(update.requests.count, 2)
        guard case .highlightRange(let target, 1, 2)? = update.requests.first
        else { return XCTFail("Expected a highlight over the emoji") }
        XCTAssertEqual(target, sessionId)

        guard
            case .writeClipboard(let id, let operation, "😀")? =
                update.requests.last
        else {
            return XCTFail("Expected the highlighted emoji on the clipboard")
        }
        XCTAssertEqual(id, sessionId)

        _ = try session.replyToClipboardWrite(
            sessionId: id,
            operationId: operation,
            success: true
        )

        let next = try session.submitKey(.character("w"), facts: facts)
        XCTAssertEqual(next.decision, .consume)
        XCTAssertEqual(next.update.requests.count, 1)
    }

    func testHighlightRangeDecodesSessionAndUTF16Range() throws {
        var raw = VUPlatformRequest()
        raw.request_type = VU_REQUEST_HIGHLIGHT_RANGE
        raw.session_id = 7
        raw.range_start = 3
        raw.range_length = 5

        let request = try PlatformRequest(raw)

        guard case .highlightRange(7, 3, 5) = request else {
            return XCTFail("Expected a highlight for session 7 at 3..<8")
        }
    }

    func testClipboardReadDecodesBothRequestIDs() throws {
        var raw = VUPlatformRequest()
        raw.request_type = VU_REQUEST_READ_CLIPBOARD
        raw.session_id = 7
        raw.operation_id = 8

        let request = try PlatformRequest(raw)

        guard case .readClipboard(7, 8) = request else {
            return XCTFail("Expected a clipboard read with both request IDs")
        }
    }

    func testClipboardReadReplyRejectsAClosedSession() throws {
        let session = try FieldSession()
        try session.close()

        XCTAssertThrowsError(
            try session.replyToClipboardRead(
                sessionId: 7,
                operationId: 8,
                text: nil
            )
        ) { error in
            guard case SessionError.closedSession = error else {
                return XCTFail("Expected closedSession, got \(error)")
            }
        }
    }

    func testClipboardWriteCopiesUTF16BeforeReleasingTheUpdate() throws {
        let expected = Array("e\u{301}\0\u{1F600}\r\n".utf16)
        var units = expected

        let request = try units.withUnsafeMutableBufferPointer { buffer in
            var raw = VUPlatformRequest()
            raw.request_type = VU_REQUEST_WRITE_CLIPBOARD
            raw.session_id = 7
            raw.operation_id = 8
            raw.text = UnsafePointer(buffer.baseAddress)
            raw.text_len = buffer.count

            let decoded = try PlatformRequest(raw)
            buffer[0] = 0
            return decoded
        }

        guard case .writeClipboard(7, 8, let text) = request else {
            return XCTFail("Expected a clipboard write with both request IDs")
        }
        XCTAssertEqual(Array(text.utf16), expected)
    }

    func testClipboardWriteDecodesEmptyTextFromANullBuffer() throws {
        var raw = VUPlatformRequest()
        raw.request_type = VU_REQUEST_WRITE_CLIPBOARD

        let request = try PlatformRequest(raw)

        guard case .writeClipboard(_, _, let text) = request else {
            return XCTFail("Expected a clipboard write")
        }
        XCTAssertTrue(text.isEmpty)
    }

    func testReplaceRangeCopiesUTF16BeforeReleasingTheUpdate() throws {
        let expected = Array("😀\0e\u{301}\r\n".utf16)
        var units = expected
        let request = try units.withUnsafeMutableBufferPointer { buffer in
            var raw = VUPlatformRequest()
            raw.request_type = VU_REQUEST_REPLACE_RANGE
            raw.session_id = 7
            raw.operation_id = 8
            raw.range_start = 4
            raw.range_length = 3
            raw.text = UnsafePointer(buffer.baseAddress)
            raw.text_len = buffer.count
            let decoded = try PlatformRequest(raw)
            buffer[0] = 0
            return decoded
        }

        guard case .replaceRange(7, 8, 4, 3, let replacement) = request else {
            return XCTFail("Unexpected replacement request")
        }
        XCTAssertEqual(replacement, expected)
    }

    func testReplaceRangeDecodesEmptyReplacement() throws {
        var raw = VUPlatformRequest()
        raw.request_type = VU_REQUEST_REPLACE_RANGE
        raw.range_length = 3

        let request = try PlatformRequest(raw)

        guard case .replaceRange(_, _, _, 3, let replacement) = request else {
            return XCTFail("Unexpected replacement request")
        }
        XCTAssertTrue(replacement.isEmpty)
    }

    func testUnsolicitedReplacementRepliesLeaveTheSessionUnchanged() throws {
        let session = try FieldSession()
        let outcomes: [FieldSnapshotOutcome] = [
            .available(text: "😀", selection: NSRange(location: 2, length: 0)),
            .acquisitionFailed,
            .targetUnavailable,
        ]

        for outcome in outcomes {
            let update = try session.replyToReplacement(
                sessionId: 7,
                operationId: 8,
                outcome: outcome
            )

            XCTAssertNil(update.failure)
            XCTAssertTrue(update.requests.isEmpty)
            XCTAssertEqual(update.uiState.mode, .insert)
        }
    }

    func testReplacementReadbackMismatchDecodes() throws {
        XCTAssertEqual(
            try FieldSessionFailure.decode(
                VU_SESSION_FAILURE_REPLACEMENT_READBACK_MISMATCH
            ),
            .replacementReadbackMismatch
        )
    }

    func testSetSelectionDecodesBothRangeFieldsAndRequestIDs() throws {
        var raw = VUPlatformRequest()
        raw.request_type = VU_REQUEST_SET_SELECTION
        raw.session_id = 7
        raw.operation_id = 8
        raw.range_start = 3
        raw.range_length = 5

        let request = try PlatformRequest(raw)

        guard case .setSelection(7, 8, 3, 5) = request else {
            return XCTFail("Unexpected selection request: \(request)")
        }
    }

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
            vu_session_release(result.handle),
            VU_STATUS_INVALID_HANDLE
        )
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
        XCTAssertNil(created.uiState.notice)
    }

    func testCloseCanBeCalledTwice() throws {
        let session = try FieldSession()
        try session.close()
        try session.close()
    }

    func testInsertModePassesCharacterThrough() throws {
        let session = try FieldSession()

        let response = try session.submitKey(
            .character("f"),
            facts: supportedFieldFacts()
        )

        XCTAssertEqual(response.decision, .passThrough)
        XCTAssertEqual(response.update.uiState.mode, .insert)
        XCTAssertEqual(response.update.uiState.pendingInput, "")
        XCTAssertEqual(session.uiState.mode, .insert)
        XCTAssertEqual(session.uiState.pendingInput, "")
    }

    func testEscapeEntersNormalAfterVerifiedSelectionReadback() throws {
        let session = try FieldSession()
        let response = try session.submitKey(
            .escape,
            facts: supportedFieldFacts()
        )

        XCTAssertEqual(response.decision, .consume)
        XCTAssertEqual(response.update.requests.count, 1)
        guard
            case .readFieldSnapshot(let sessionId, let operationId)? =
                response.update.requests.first
        else { return XCTFail("Expected a snapshot request") }

        let update = try session.replyToSnapshot(
            sessionId: sessionId,
            operationId: operationId,
            outcome: .available(
                text: "a😀",
                selection: NSRange(location: 3, length: 0)
            )
        )

        XCTAssertNil(update.failure)
        XCTAssertEqual(update.uiState.mode, .insert)
        XCTAssertEqual(update.requests.count, 1)
        guard
            case .setSelection(
                let targetSession,
                let caretOperation,
                let offset,
                0
            )? =
                update.requests.first
        else { return XCTFail("Expected a caret request") }
        XCTAssertEqual(targetSession, sessionId)
        XCTAssertEqual(offset, 1)
        XCTAssertEqual(session.uiState.mode, .insert)

        let completed = try session.replyToSelectionChange(
            sessionId: targetSession,
            operationId: caretOperation,
            outcome: .finished(
                readback: .available(
                    text: "a😀",
                    selection: NSRange(location: 1, length: 0)
                )
            )
        )

        XCTAssertNil(completed.failure)
        XCTAssertTrue(completed.requests.isEmpty)
        XCTAssertEqual(completed.uiState.mode, .normal)
        XCTAssertEqual(session.uiState.mode, .normal)
    }

    func testInsertPlacementMovesTheCaretBeforePassingTypingToTheHost() throws {
        let facts = supportedFieldFacts()

        for (key, expected): (Unicode.Scalar, Int) in [
            ("a", 5), ("A", 6), ("I", 2),
        ] {
            let session = try FieldSession()
            var field = BridgeTestField(text: "  a😀b\nnext", caret: 5)
            _ = try field.finishMotion(
                session.submitKey(.escape, facts: facts),
                in: session
            )
            XCTAssertEqual(field.caret, 3)

            let command = try session.submitKey(.character(key), facts: facts)

            XCTAssertEqual(command.decision, .consume)
            XCTAssertEqual(command.update.uiState.mode, .normal)

            let entered = try field.finishMotion(command, in: session)

            XCTAssertNil(entered.failure)
            XCTAssertEqual(entered.uiState.mode, .insert)
            XCTAssertEqual(field.caret, expected, "\(key)")

            let typing = try session.submitKey(.character("x"), facts: facts)
            XCTAssertEqual(typing.decision, .passThrough)
        }
    }

    func testGgWarnsOnlyWhenCompleteAndNextKeyClearsTheNotice() throws {
        let session = try FieldSession()
        let facts = supportedFieldFacts()
        var field = BridgeTestField(text: "one two")

        let entered = try field.finishMotion(
            session.submitKey(.escape, facts: facts),
            in: session
        )
        XCTAssertEqual(entered.uiState.mode, .normal)

        let prefix = try session.submitKey(.character("g"), facts: facts)

        XCTAssertEqual(prefix.update.uiState.pendingInput, "g")
        XCTAssertNil(prefix.update.uiState.notice)
        XCTAssertTrue(prefix.update.requests.isEmpty)

        let completed = try session.submitKey(.character("g"), facts: facts)

        XCTAssertEqual(completed.update.uiState.pendingInput, "")
        XCTAssertEqual(
            completed.update.uiState.notice,
            .warning(.unsupportedCommand(command: "gg"))
        )
        XCTAssertEqual(session.uiState.notice, completed.update.uiState.notice)
        XCTAssertNil(completed.update.failure)
        XCTAssertTrue(completed.update.requests.isEmpty)

        let next = try session.submitKey(.character("d"), facts: facts)

        XCTAssertEqual(next.update.uiState.pendingInput, "d")
        XCTAssertNil(next.update.uiState.notice)
        XCTAssertNil(session.uiState.notice)
    }

    func testCtrlRQueuedBehindUndoKeepsItsModifierAndHandlesEmptyRedo() throws {
        let session = try FieldSession()
        let facts = supportedFieldFacts()
        var field = BridgeTestField(text: "abc")
        let entered = try field.finishMotion(
            session.submitKey(.escape, facts: facts),
            in: session
        )
        XCTAssertEqual(entered.uiState.mode, .normal)

        let undo = try session.submitKey(.character("u"), facts: facts)
        guard
            case .historyStep(let sessionId, let undoId, .undo)? =
                undo.update.requests.first
        else { return XCTFail("Expected an undo request") }

        let redo = try session.submitKey(
            .character("r"),
            modifiers: .control,
            facts: facts
        )

        XCTAssertEqual(redo.decision, .deferInput)
        XCTAssertTrue(redo.update.requests.isEmpty)

        let unchanged = FieldSnapshotOutcome.available(
            text: field.text,
            selection: NSRange(location: field.caret, length: 0)
        )
        let resumed = try session.replyToHistoryStep(
            sessionId: sessionId,
            operationId: undoId,
            outcome: .posted(readback: unchanged)
        )

        let requests = resumed.requests
        guard requests.count == 2,
            case .discardInputs(_, let discarded) = requests[0],
            case .historyStep(let target, let redoId, .redo) = requests[1]
        else { return XCTFail("Expected to release Ctrl-R and request redo") }
        XCTAssertEqual(discarded, [redo.inputId])
        XCTAssertEqual(target, sessionId)
        XCTAssertNotEqual(redoId, undoId)

        let finished = try session.replyToHistoryStep(
            sessionId: target,
            operationId: redoId,
            outcome: .posted(readback: unchanged)
        )

        XCTAssertNil(finished.failure)
        XCTAssertTrue(finished.requests.isEmpty)
        XCTAssertEqual(finished.uiState.mode, .normal)
        XCTAssertEqual(finished.uiState.pendingInput, "")

        let insert = try session.submitKey(.character("i"), facts: facts)
        XCTAssertEqual(insert.decision, .consume)
        XCTAssertEqual(insert.update.uiState.mode, .insert)
    }

    func testHistoryStepRejectsAnUnknownDirection() {
        var request = VUPlatformRequest()
        request.request_type = VU_REQUEST_HISTORY_STEP
        request.history_direction = UInt32.max

        XCTAssertThrowsError(try PlatformRequest(request)) { error in
            guard case SessionError.invalidHistoryDirection(let tag) = error
            else { return XCTFail("Unexpected error: \(error)") }

            XCTAssertEqual(tag, UInt32.max)
        }
    }

    func testFindThenReturnToHostTypingThroughBridge() throws {
        let session = try FieldSession()
        let text = "a😀i"
        var caret = 1

        enum UnexpectedRequest: Error {
            case highlightRange
            case deleteRange
            case replaceRange
            case discardInputs
            case deliverInputs
            case historyStep
            case readClipboard
            case writeClipboard
        }

        func fulfill(_ request: PlatformRequest) throws -> FieldSessionUpdate {
            switch request {
            case .readFieldSnapshot(let sessionId, let operationId):
                return try session.replyToSnapshot(
                    sessionId: sessionId,
                    operationId: operationId,
                    outcome: .available(
                        text: text,
                        selection: NSRange(location: caret, length: 0)
                    )
                )
            case .setSelection(
                let sessionId,
                let operationId,
                let offset,
                let length
            ):
                XCTAssertEqual(length, 0)
                caret = Int(offset)
                return try session.replyToSelectionChange(
                    sessionId: sessionId,
                    operationId: operationId,
                    outcome: .finished(
                        readback: .available(
                            text: text,
                            selection: NSRange(location: caret, length: 0)
                        )
                    )
                )
            case .highlightRange:
                throw UnexpectedRequest.highlightRange
            case .deleteRange:
                throw UnexpectedRequest.deleteRange
            case .replaceRange:
                throw UnexpectedRequest.replaceRange
            case .discardInputs:
                throw UnexpectedRequest.discardInputs
            case .deliverInputs:
                throw UnexpectedRequest.deliverInputs
            case .historyStep:
                throw UnexpectedRequest.historyStep
            case .readClipboard:
                throw UnexpectedRequest.readClipboard
            case .writeClipboard:
                throw UnexpectedRequest.writeClipboard
            }
        }

        func finishMotion(_ response: FieldKeyResponse) throws {
            XCTAssertEqual(response.decision, .consume)
            XCTAssertNil(response.update.failure)
            XCTAssertEqual(response.update.requests.count, 1)
            let planned = try fulfill(XCTUnwrap(response.update.requests.first))
            XCTAssertNil(planned.failure)
            XCTAssertEqual(planned.requests.count, 1)
            let verified = try fulfill(XCTUnwrap(planned.requests.first))
            XCTAssertNil(verified.failure)
            XCTAssertEqual(verified.uiState.mode, .normal)
            XCTAssertTrue(verified.requests.isEmpty)
        }

        try finishMotion(
            session.submitKey(.escape, facts: supportedFieldFacts())
        )
        XCTAssertEqual(caret, 0)

        let prefix = try session.submitKey(
            .character("f"),
            facts: supportedFieldFacts()
        )
        XCTAssertEqual(prefix.decision, .consume)
        XCTAssertEqual(prefix.update.uiState.pendingInput, "f")
        XCTAssertTrue(prefix.update.requests.isEmpty)

        try finishMotion(
            session.submitKey(.character("i"), facts: supportedFieldFacts())
        )
        XCTAssertEqual(caret, 3)

        let insert = try session.submitKey(
            .character("i"),
            facts: supportedFieldFacts()
        )
        XCTAssertEqual(insert.decision, .consume)
        XCTAssertEqual(insert.update.uiState.mode, .insert)
        XCTAssertTrue(insert.update.requests.isEmpty)
        XCTAssertNil(insert.update.failure)

        let typing = try session.submitKey(
            .character("x"),
            facts: supportedFieldFacts()
        )
        XCTAssertEqual(typing.decision, .passThrough)
        XCTAssertEqual(session.uiState.mode, .insert)
        XCTAssertNil(typing.update.failure)
        XCTAssertTrue(typing.update.requests.isEmpty)
    }

    func testDeliveredReceiptRequestsNextDeferredInput() throws {
        let session = try FieldSession()
        let facts = supportedFieldFacts()
        var field = BridgeTestField(text: "one two")

        let entered = try field.finishMotion(
            session.submitKey(.escape, facts: facts),
            in: session
        )
        XCTAssertEqual(entered.uiState.mode, .normal)
        let motion = try session.submitKey(.character("w"), facts: facts)
        let i = try session.submitKey(.character("i"), facts: facts)
        let x = try session.submitKey(.character("x"), facts: facts)
        XCTAssertEqual(i.decision, .deferInput)
        XCTAssertEqual(x.decision, .deferInput)

        let completed = try field.finishMotion(motion, in: session)
        guard completed.requests.count == 2,
            case .discardInputs(_, let discarded) = completed.requests[0],
            case .deliverInputs(let sessionId, let xOperation, let batch) =
                completed.requests[1]
        else {
            return XCTFail("Expected to discard i and request delivery of x")
        }
        XCTAssertEqual(discarded, [i.inputId])
        XCTAssertEqual(batch, [x.inputId])

        let y = try session.submitKey(.character("y"), facts: facts)
        XCTAssertEqual(y.decision, .deferInput)
        XCTAssertTrue(y.update.requests.isEmpty)

        let acknowledged = try session.replyToInputDelivery(
            sessionId: sessionId,
            operationId: xOperation,
            outcome: .delivered
        )

        XCTAssertNil(acknowledged.failure)
        guard acknowledged.requests.count == 1,
            case .deliverInputs(let target, let yOperation, let nextBatch) =
                acknowledged.requests[0]
        else { return XCTFail("Expected one delivery request for y") }
        XCTAssertEqual(target, sessionId)
        XCTAssertNotEqual(yOperation, xOperation)
        XCTAssertEqual(nextBatch, [y.inputId])
    }

    func testDelayed3feixDeliversRetainedXAfterVerifiedFind() throws {
        let session = try FieldSession()
        let facts = supportedFieldFacts()
        var field = BridgeTestField(text: "e e e e")
        var retained: [UInt64: String] = [:]

        let entered = try field.finishMotion(
            session.submitKey(.escape, facts: facts),
            in: session
        )
        XCTAssertEqual(entered.uiState.mode, .normal)

        for (key, pending): (Unicode.Scalar, String) in [
            ("3", "3"), ("f", "3f"),
        ] {
            let prefix = try session.submitKey(.character(key), facts: facts)
            XCTAssertEqual(prefix.decision, .consume)
            XCTAssertEqual(prefix.update.uiState.pendingInput, pending)
            XCTAssertTrue(prefix.update.requests.isEmpty)
        }
        let find = try session.submitKey(.character("e"), facts: facts)
        XCTAssertEqual(find.decision, .consume)
        XCTAssertEqual(find.update.uiState.pendingInput, "")

        func deferKey(_ key: Unicode.Scalar) throws -> UInt64 {
            let response = try session.submitKey(.character(key), facts: facts)
            XCTAssertEqual(response.decision, .deferInput)
            XCTAssertTrue(response.update.requests.isEmpty)
            retained[response.inputId] = String(key)
            return response.inputId
        }
        let i = try deferKey("i")
        let x = try deferKey("x")
        XCTAssertEqual(field.caret, 0)

        let verified = try field.finishMotion(find, in: session)
        XCTAssertNil(verified.failure)
        XCTAssertEqual(verified.uiState.mode, .insert)
        XCTAssertEqual(field.caret, 6)
        guard verified.requests.count == 2,
            case .discardInputs(let source, let discarded) = verified.requests[
                0
            ],
            case .deliverInputs(let target, let operation, let batch) =
                verified.requests[1]
        else { return XCTFail("Expected discard followed by delivery") }
        XCTAssertEqual(source, target)
        XCTAssertEqual(discarded, [i])
        XCTAssertEqual(batch, [x])

        for id in discarded {
            _ = try XCTUnwrap(retained.removeValue(forKey: id))
        }
        XCTAssertEqual(retained, [x: "x"])
        for id in batch {
            let key = try XCTUnwrap(retained.removeValue(forKey: id))
            field.text = (field.text as NSString).replacingCharacters(
                in: NSRange(location: field.caret, length: 0),
                with: key
            )
            field.caret += key.utf16.count
        }
        let acknowledged = try session.replyToInputDelivery(
            sessionId: target,
            operationId: operation,
            outcome: .delivered
        )

        XCTAssertNil(acknowledged.failure)
        XCTAssertTrue(acknowledged.requests.isEmpty)
        XCTAssertEqual(field.text, "e e e xe")
        XCTAssertEqual(field.caret, 7)
        XCTAssertTrue(retained.isEmpty)
    }

    func testInvalidSnapshotCompletesAcquisitionAndAllowsTyping() throws {
        for location in [-1, 4] {
            let session = try FieldSession()
            let escape = try session.submitKey(
                .escape,
                facts: supportedFieldFacts()
            )
            guard
                case .readFieldSnapshot(let id, let op)? = escape.update
                    .requests.first
            else { return XCTFail("Expected a snapshot request") }

            let update = try session.replyToSnapshot(
                sessionId: id,
                operationId: op,
                outcome: .available(
                    text: "abc",
                    selection: NSRange(location: location, length: 0)
                )
            )

            XCTAssertEqual(update.failure, .snapshotAcquisitionFailed)
            XCTAssertEqual(update.uiState.mode, .insert)
            XCTAssertTrue(update.requests.isEmpty)
            let typing = try session.submitKey(
                .character("x"),
                facts: supportedFieldFacts()
            )
            XCTAssertEqual(typing.decision, .passThrough)
            XCTAssertNil(typing.update.failure)
        }
    }

    func testInvalidSelectionReadbackReportsUnavailableAndStaysInInsert() throws
    {
        for location in [-1, 4] {
            let session = try FieldSession()
            let escape = try session.submitKey(
                .escape,
                facts: supportedFieldFacts()
            )
            guard
                case .readFieldSnapshot(let id, let op)? = escape.update
                    .requests.first
            else { return XCTFail("Expected a snapshot request") }
            let plan = try session.replyToSnapshot(
                sessionId: id,
                operationId: op,
                outcome: .available(
                    text: "abc",
                    selection: NSRange(location: 2, length: 0)
                )
            )
            guard
                case .setSelection(let caretSession, let caretOp, _, 0)? = plan
                    .requests.first
            else { return XCTFail("Expected a caret request") }

            let update = try session.replyToSelectionChange(
                sessionId: caretSession,
                operationId: caretOp,
                outcome: .finished(
                    readback: .available(
                        text: "abc",
                        selection: NSRange(location: location, length: 0)
                    )
                )
            )

            XCTAssertEqual(update.failure, .selectionReadbackUnavailable)
            XCTAssertEqual(session.uiState.mode, .insert)
            XCTAssertTrue(update.requests.isEmpty)
        }
    }

    func testDecodesErrorNoticesAndPreservesQueueLimit() throws {
        var raw = VUUserFacingNotice()
        raw.severity = VU_USER_NOTICE_TYPE_ERROR
        raw.code = VU_USER_NOTICE_ERROR_SELECTION_READBACK_MISMATCH

        XCTAssertEqual(
            try decodeUserFacingNotice(raw),
            .error(.selectionReadbackMismatch)
        )

        raw.code = VU_USER_NOTICE_ERROR_INPUT_QUEUE_OVERFLOW
        raw.queue_limit = 17

        XCTAssertEqual(
            try decodeUserFacingNotice(raw),
            .error(.inputQueueOverflow(limit: 17))
        )
    }

    func testDecodesOnlyTheDeclaredCommandBytes() throws {
        let bytes = Array("yyx".utf8)
        let notice = try bytes.withUnsafeBufferPointer { buffer in
            var raw = VUUserFacingNotice()
            raw.severity = VU_USER_NOTICE_TYPE_WARNING
            raw.code = VU_USER_NOTICE_WARNING_UNSUPPORTED_COMMAND
            raw.command_keys = buffer.baseAddress
            raw.command_keys_len = 2

            return try decodeUserFacingNotice(raw)
        }

        XCTAssertEqual(notice, .warning(.unsupportedCommand(command: "yy")))
    }

    private func assertInvalidNotice(
        _ raw: VUUserFacingNotice,
        file: StaticString = #filePath,
        line: UInt = #line
    ) {
        XCTAssertThrowsError(
            try decodeUserFacingNotice(raw),
            file: file,
            line: line
        ) { error in
            guard case SessionError.invalidUserFacingNotice = error else {
                return XCTFail(
                    "Unexpected error: \(error)",
                    file: file,
                    line: line
                )
            }
        }
    }

    func testRejectsUnknownNoticeSeverityAndCode() {
        var raw = VUUserFacingNotice()
        raw.severity = UInt32.max
        raw.code = VU_USER_NOTICE_ERROR_SELECTION_READBACK_MISMATCH
        assertInvalidNotice(raw)

        raw.severity = VU_USER_NOTICE_TYPE_ERROR
        raw.code = UInt32.max
        assertInvalidNotice(raw)
    }

    func testRejectsMissingEmptyAndInvalidUTF8CommandKeys() {
        var raw = VUUserFacingNotice()
        raw.severity = VU_USER_NOTICE_TYPE_WARNING
        raw.code = VU_USER_NOTICE_WARNING_UNSUPPORTED_COMMAND
        raw.command_keys_len = 1
        assertInvalidNotice(raw)

        let bytes: [UInt8] = [0xFF]
        bytes.withUnsafeBufferPointer { buffer in
            var raw = raw
            raw.command_keys = buffer.baseAddress
            raw.command_keys_len = 0
            assertInvalidNotice(raw)

            raw.command_keys_len = buffer.count
            assertInvalidNotice(raw)
        }
    }

    func testDecodesVisualMode() throws {
        var raw = VUOwnedUiState()
        raw.status = VU_STATUS_OK
        raw.mode = VU_MODE_VISUAL

        let state = try decodeSessionUiState(raw)

        XCTAssertEqual(state.mode, .visual)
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
                    pending_text_len: buffer.count,
                    notice: VUUserFacingNotice()
                )
            )
        }
        // This fixture is Swift-owned: never pass it to the Rust free function.
        bytes = Array(repeating: 0, count: bytes.count)

        XCTAssertEqual(state.mode, .normal)
        XCTAssertEqual(state.pendingInput, expected)
    }

    func testActiveCompositionPassesEscapeAndModifiedKeysThrough() throws {
        let session = try FieldSession()
        let inputs: [(FieldKey, KeyModifiers)] = [
            (.escape, []),
            (.character("f"), [.shift]),
            (.character("x"), [.control, .alt, .meta]),
            (.escape, [.shift, .control, .alt, .meta]),
            (.character("😀"), []),
        ]

        for (key, modifiers) in inputs {
            let response = try session.submitKey(
                key,
                modifiers: modifiers,
                facts: supportedFieldFacts(composition: .active)
            )
            XCTAssertEqual(response.decision, .passThrough)
            XCTAssertEqual(response.update.uiState.mode, .insert)
            XCTAssertEqual(response.update.uiState.pendingInput, "")
            XCTAssertEqual(session.uiState.mode, .insert)
            XCTAssertEqual(session.uiState.pendingInput, "")
        }
        try session.close()
    }

    func testSubmittingAfterCloseThrowsClosedSession() throws {
        let session = try FieldSession()
        try session.close()

        XCTAssertThrowsError(
            try session.submitKey(.character("f"), facts: supportedFieldFacts())
        ) { error in
            guard case SessionError.closedSession = error else {
                return XCTFail("Expected closedSession, got \(error)")
            }
        }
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
                        pending_text_len: buffer.count,
                        notice: VUUserFacingNotice()
                    )
                )
            ) { error in
                guard case SessionError.invalidPendingText = error else {
                    return XCTFail("Expected invalidPendingText, got \(error)")
                }
            }
        }
    }
}
