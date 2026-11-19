@preconcurrency import ApplicationServices
import Foundation
import OSLog

private let log = Logger(
    subsystem: "com.balatero.VimUniversal", category: "motion-spike")

extension FieldSnapshotOutcome {
    static func read(from element: AXUIElement) -> Self {
        // Ensure we aren't trying to read from a secure field
        var subroleValue: CFTypeRef?
        let subroleStatus = AXUIElementCopyAttributeValue(
            element, kAXSubroleAttribute as CFString, &subroleValue)

        switch subroleStatus {
        case .success:
            guard let subrole = subroleValue as? String,
                subrole != kAXSecureTextFieldSubrole
            else {
                return .acquisitionFailed
            }
        case .attributeUnsupported, .noValue:
            break
        case .invalidUIElement:
            return .targetUnavailable
        default:
            return .acquisitionFailed
        }

        // Read the text contents
        var textValue: CFTypeRef?
        let textStatus = AXUIElementCopyAttributeValue(
            element, kAXValueAttribute as CFString, &textValue)

        if textStatus == .invalidUIElement { return .targetUnavailable }
        guard textStatus == .success, let text = textValue as? String else {
            return .acquisitionFailed
        }

        // Read the selection (position, length) range
        var selectionValue: CFTypeRef?
        let selectionValueStatus = AXUIElementCopyAttributeValue(
            element, kAXSelectedTextRangeAttribute as CFString, &selectionValue)

        if selectionValueStatus == .invalidUIElement {
            return .targetUnavailable
        }
        guard
            selectionValueStatus == .success,
            let selectionValue,
            CFGetTypeID(selectionValue) == AXValueGetTypeID()
        else {
            return .acquisitionFailed
        }

        let axValue = selectionValue as! AXValue
        var range = CFRange()

        guard AXValueGetValue(axValue, .cfRange, &range) else {
            return .acquisitionFailed
        }

        return .available(
            text: text,
            selection: NSRange(location: range.location, length: range.length),
        )
    }
}

private func setFixtureCaret(on element: AXUIElement, offset: UInt64)
    -> CaretChangeOutcome
{
    guard let location = Int(exactly: offset) else {
        return .refusedBeforeChange
    }
    var range = CFRange(location: location, length: 0)
    guard let value = AXValueCreate(.cfRange, &range) else {
        return .refusedBeforeChange
    }

    let status = AXUIElementSetAttributeValue(
        element, kAXSelectedTextRangeAttribute as CFString, value)
    guard status == .success else {
        log.error("AX caret write failed: \(status.rawValue)")
        return .unresolved
    }

    let readback = FieldSnapshotOutcome.read(from: element)
    if case .available(_, let selection) = readback {
        log.notice(
            "Caret readback: (\(selection.location), \(selection.length))")
    }
    return .finished(readback: readback)
}

extension FieldSession {
    public func fulfillRequests(
        _ initial: FieldSessionUpdate, on element: AXUIElement
    ) throws
        -> FieldSessionUpdate
    {
        var update = initial
        while let request = update.requests.first {
            switch request {
            case .readFieldSnapshot(let sessionId, let operationId):
                let snapshot = FieldSnapshotOutcome.read(from: element)
                if case .available(let text, let selection) = snapshot {
                    log.notice(
                        "Field snapshot: (\(selection.location), \(selection.length)) text=\(text.debugDescription, privacy: .public)"
                    )
                }
                update = try replyToSnapshot(
                    sessionId: sessionId, operationId: operationId,
                    outcome: snapshot)

            case .setCaret(let sessionId, let operationId, let offset):
                log.notice("Rust requested caret at \(offset)")
                update = try replyToCaretChange(
                    sessionId: sessionId, operationId: operationId,
                    outcome: setFixtureCaret(on: element, offset: offset))
            }
        }
        return update
    }
}

/// Runs Escape followed by a forward find against the startup fixture field.
public func runFixtureMotionSpike(on element: AXUIElement) throws {
    let session = try FieldSession()
    // The spike targets the fixture's editable fields. The snapshot reader rejects secure fields.
    let facts = FieldInputFacts(
        canReadTextAndSelection: true, canSetSelection: true, isPassword: false,
        composition: .unknown)

    let keys: [FieldKey] = [.escape, .character("f"), .character("i")]
    for key in keys {
        let response = try session.submitKey(key, facts: facts)
        let update = try session.fulfillRequests(response.update, on: element)
        if let failure = update.failure {
            log.error(
                "Motion spike failed after \(String(describing: key), privacy: .public): \(String(describing: failure), privacy: .public)"
            )
            return
        }

        log.notice(
            "After \(String(describing: key), privacy: .public): mode=\(String(describing: update.uiState.mode), privacy: .public), pending='\(update.uiState.pendingInput, privacy: .public)', requests=\(response.update.requests.count)"
        )
    }
}
