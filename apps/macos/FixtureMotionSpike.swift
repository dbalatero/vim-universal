@preconcurrency import ApplicationServices
import Foundation
import OSLog

private let log = Logger(
    subsystem: "com.balatero.VimUniversal",
    category: "motion-spike"
)

extension FieldSnapshotOutcome {
    static func read(from element: AXUIElement) -> Self {
        // TODO: remove this entirely
        return AXFieldAdapter(element).readSnapshot()
    }
}

private func setFixtureCaret(on element: AXUIElement, offset: UInt64)
    -> CaretChangeOutcome
{
    return AXFieldAdapter(element).setCaret(atUTF16Offset: offset)
}

extension FieldSession {
    public func fulfillRequests(
        _ initial: FieldSessionUpdate,
        on element: AXUIElement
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
                    sessionId: sessionId,
                    operationId: operationId,
                    outcome: snapshot
                )

            case .setCaret(let sessionId, let operationId, let offset):
                log.notice("Rust requested caret at \(offset)")
                update = try replyToCaretChange(
                    sessionId: sessionId,
                    operationId: operationId,
                    outcome: setFixtureCaret(on: element, offset: offset)
                )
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
        canReadTextAndSelection: true,
        canSetSelection: true,
        isPassword: false,
        composition: .unknown
    )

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
