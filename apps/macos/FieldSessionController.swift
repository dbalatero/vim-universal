import AppKit
import Dispatch
import OSLog

private let log = Logger(
    subsystem: "com.balatero.VimUniversal",
    category: "controller"
)

@MainActor
public final class FieldSessionController {
    internal final class FocusedField {
        // Reads and updates this host field.
        let adapter: any FieldAdapter

        // Owns the Rust session for this field.
        let session: FieldSession

        // Caches field capabilities for the next keypress.
        var facts: FieldInputFacts

        // Cached process ID this field belongs to
        let processID: pid_t

        var retainedEvents: [UInt64: CGEvent] = [:]

        init(
            adapter: any FieldAdapter,
            session: FieldSession,
            facts: FieldInputFacts,
            processID: pid_t
        ) {
            self.adapter = adapter
            self.session = session
            self.facts = facts
            self.processID = processID
        }
    }

    // Keeps track of the currently focused field
    private var focused: FocusedField?

    // Shows a statusline below the field when actively in Vim mode(s)
    private let statusline = FieldStatusline()

    private let postEvent: (CGEvent, pid_t) -> Void

    public convenience init() {
        self.init(postEvent: { event, pid in event.postToPid(pid) })
    }

    public init(postEvent: @escaping (CGEvent, pid_t) -> Void) {
        focused = nil
        self.postEvent = postEvent
    }

    public func focusChanged(to field: (any FieldAdapter)?) throws {
        guard let field else {
            setFocused(nil)
            return
        }

        // If field == focused, we don't want to reset FieldSession - simply
        // ignore.
        if let focused, focused.adapter.representsSameField(as: field) {
            return
        }

        setFocused(nil)

        guard let processID = field.readProcessID(),
            let facts = field.readInputFacts()
        else { return }

        focused = FocusedField(
            adapter: field,
            session: try FieldSession(),
            facts: facts,
            processID: processID
        )
        setFocused(focused)
    }

    public func handleKey(
        _ key: FieldKey,
        modifiers: KeyModifiers = [],
        targetPID: pid_t,
        event: CGEvent
    )
        -> KeyHandlingDecision
    {
        guard let focused, focused.processID == targetPID else {
            return .passThrough
        }

        let keyKind: String
        switch key {
        case .escape: keyKind = "Escape"
        case .character: keyKind = "Character"
        }

        do {
            let response = try focused.session.submitKey(
                key,
                modifiers: modifiers,
                facts: focused.facts,
            )

            if response.decision == .deferInput {
                // We are submitting keys too quickly, so we need to retain this
                // event to handle it later.
                focused.retainedEvents[response.inputId] = event
            }

            let decision = String(describing: response.decision)
            log.notice(
                "\(keyKind, privacy: .public): \(decision, privacy: .public), requests: \(response.update.requests.count)"
            )
            DispatchQueue.main.async {
                // Returning to the same field starts a new session.
                guard self.focused?.session === focused.session else { return }

                do {
                    let update = try self.fulfillPlatformRequests(
                        in: response.update,
                        for: focused
                    )

                    if let failure = update.failure {
                        log.error(
                            "\(keyKind, privacy: .public) failed: \(String(describing: failure), privacy: .public)"
                        )
                    } else {
                        log.notice(
                            "After \(keyKind, privacy: .public): mode=\(String(describing: update.uiState.mode), privacy: .public)"
                        )
                    }
                } catch {
                    log.error(
                        "Could not fulfill \(keyKind, privacy: .public) requests: \(error)"
                    )
                }
            }

            return response.decision
        } catch {
            log.error("Could not submit \(keyKind, privacy: .public): \(error)")
        }

        return KeyHandlingDecision.passThrough

    }

    private func setFocused(_ field: FocusedField?) {
        focused = field
        statusline.update(nil)
    }

    func fulfillPlatformRequests(
        in initialUpdate: FieldSessionUpdate,
        for field: FocusedField
    ) throws -> FieldSessionUpdate {
        var pendingUpdates = [initialUpdate]

        var lastUpdate = initialUpdate
        while !pendingUpdates.isEmpty {
            let update = pendingUpdates.removeFirst()
            lastUpdate = update

            // When a platform request comes back, update the visible UI state
            statusline.update(
                update.uiState,
                readVisibleBounds: field.adapter.readVisibleBounds
            )

            for request in update.requests {
                switch request {
                case .readFieldSnapshot(let sessionId, let operationId):
                    let snapshot = field.adapter.readSnapshot()
                    if case .available(let text, let selection) = snapshot {
                        log.notice(
                            "Field snapshot: (\(selection.location), \(selection.length)) text=\(text.debugDescription, privacy: .public)"
                        )
                    }

                    pendingUpdates.append(
                        try field.session.replyToSnapshot(
                            sessionId: sessionId,
                            operationId: operationId,
                            outcome: snapshot
                        )
                    )
                case .setCaret(let sessionId, let operationId, let offset):
                    log.notice("Rust requested caret at \(offset)")
                    pendingUpdates.append(
                        try field.session.replyToCaretChange(
                            sessionId: sessionId,
                            operationId: operationId,
                            outcome: field.adapter.setCaret(
                                atUTF16Offset: offset
                            )
                        )
                    )
                case .deleteRange:
                    throw SessionError.unsupportedDeleteRange
                case .discardInputs(_, let inputIds):
                    for inputId in inputIds {
                        field.retainedEvents.removeValue(forKey: inputId)
                    }
                case .deliverInputs(
                    let sessionId,
                    let operationId,
                    let inputIds
                ):
                    var postedCount = 0
                    for inputId in inputIds {
                        guard self.focused?.session === field.session,
                            let event = field.retainedEvents[inputId]
                        else { break }

                        postEvent(event, field.processID)
                        postedCount += 1
                    }

                    // Ensure we always clean retained events
                    for inputId in inputIds {
                        field.retainedEvents.removeValue(forKey: inputId)
                    }

                    let outcome: InputDeliveryOutcome
                    if postedCount == inputIds.count {
                        outcome = .delivered
                    } else if postedCount == 0 {
                        outcome = .refused
                    } else {
                        outcome = .partial
                    }

                    pendingUpdates.append(
                        try field.session.replyToInputDelivery(
                            sessionId: sessionId,
                            operationId: operationId,
                            outcome: outcome
                        )
                    )
                }
            }
        }

        return lastUpdate
    }
}
