import AppKit
import Carbon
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
    private let blockCursor = FieldBlockCursor()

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

            Task { @MainActor in
                // Returning to the same field starts a new session.
                guard self.focused?.session === focused.session else { return }

                do {
                    let update = try await self.fulfillPlatformRequests(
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

    private func sendHistoryStep(
        _ direction: HistoryDirection,
        in field: FocusedField
    ) async -> HistoryStepOutcome {
        guard focused?.session === field.session else {
            return .notPosted(readback: .targetUnavailable)
        }

        let readback = field.adapter.readSnapshot()
        guard
            case .available(let originalText, let originalSelection) = readback
        else { return .notPosted(readback: readback) }

        let z = CGKeyCode(kVK_ANSI_Z)
        guard
            let down = CGEvent(
                keyboardEventSource: nil,
                virtualKey: z,
                keyDown: true
            ),
            let up = CGEvent(
                keyboardEventSource: nil,
                virtualKey: z,
                keyDown: false
            )
        else { return .notPosted(readback: readback) }

        let modifiers: CGEventFlags =
            switch direction {
            case .undo: .maskCommand
            }
        down.flags = modifiers
        up.flags = modifiers

        postManualEvent(down, field.processID)
        postManualEvent(up, field.processID)

        let clock = ContinuousClock()
        let deadline = clock.now.advanced(by: .milliseconds(100))

        while true {
            guard focused?.session === field.session else {
                return .posted(readback: .targetUnavailable)
            }

            let latest = field.adapter.readSnapshot()
            guard case .available(let text, let selection) = latest else {
                return .posted(readback: latest)
            }

            let textChanged = !text.utf16.elementsEqual(originalText.utf16)
            let selectionChanged = selection != originalSelection

            if textChanged || selectionChanged {
                return .posted(readback: latest)
            }

            if clock.now >= deadline { return .posted(readback: latest) }

            do {
                try await Task.sleep(for: .milliseconds(10))
            } catch {
                return .posted(readback: .acquisitionFailed)
            }
        }
    }

    private func deleteRange(
        in field: FocusedField,
        start: UInt64,
        length: UInt64,
    ) async -> FieldSnapshotOutcome {
        guard focused?.session === field.session else {
            return .targetUnavailable
        }

        let outcome = field.adapter.setSelection(
            atUTF16Start: start,
            withUTF16Length: length
        )

        guard case .finished(let readback) = outcome else {
            return field.adapter.readSnapshot()
        }

        guard case .available(let originalText, let selection) = readback,
            length > 0,
            UInt64(exactly: selection.location) == start,
            UInt64(exactly: selection.length) == length
        else { return readback }

        let backspace: CGKeyCode = 51
        guard
            let down = CGEvent(
                keyboardEventSource: nil,
                virtualKey: backspace,
                keyDown: true
            ),
            let up = CGEvent(
                keyboardEventSource: nil,
                virtualKey: backspace,
                keyDown: false
            )
        else { return readback }

        down.flags = []
        up.flags = []

        guard focused?.session === field.session else {
            return .targetUnavailable
        }

        postManualEvent(down, field.processID)
        postManualEvent(up, field.processID)

        let clock = ContinuousClock()
        let deadline = clock.now.advanced(by: .milliseconds(100))

        while true {
            guard focused?.session === field.session else {
                return .targetUnavailable
            }

            let latest = field.adapter.readSnapshot()
            guard case .available(let text, let selection) = latest else {
                return latest
            }

            if selection.length == 0
                && !text.utf16.elementsEqual(originalText.utf16)
            {
                return latest
            }
            if clock.now >= deadline { return latest }

            do {
                try await Task.sleep(for: .milliseconds(10))
            } catch {
                return .acquisitionFailed
            }
        }
    }

    private func setFocused(_ field: FocusedField?) {
        focused = field
        statusline.update(nil)
        blockCursor.hide()
    }

    func fulfillPlatformRequests(
        in initialUpdate: FieldSessionUpdate,
        for field: FocusedField
    ) async throws -> FieldSessionUpdate {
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
                case .deleteRange(
                    let sessionId,
                    let operationId,
                    let utf16Start,
                    let utf16Length
                ):
                    let readback = await deleteRange(
                        in: field,
                        start: utf16Start,
                        length: utf16Length
                    )

                    let update = try field.session.replyToDeletion(
                        sessionId: sessionId,
                        operationId: operationId,
                        outcome: readback,
                    )

                    guard self.focused?.session === field.session else {
                        return update
                    }

                    pendingUpdates.append(update)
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
                case .historyStep(let sessionId, let operationId, let direction):
                    let outcome = await sendHistoryStep(direction, in: field)
                    let update = try field.session.replyToHistoryStep(
                        sessionId: sessionId,
                        operationId: operationId,
                        outcome: outcome
                    )

                    guard self.focused?.session === field.session else {
                        return update
                    }

                    pendingUpdates.append(update)
                }
            }
        }

        // Follow the observed caret after the host has finished the operation.
        if focused?.session === field.session {
            if lastUpdate.uiState.mode == .normal,
                let adapter = field.adapter as? AXFieldAdapter
            {
                blockCursor.track(adapter)
            } else {
                blockCursor.hide()
            }
        }

        return lastUpdate
    }

    private func postManualEvent(_ event: CGEvent, _ pid: pid_t) {
        event.setIntegerValueField(
            .eventSourceUserData,
            value: manualEventMarker
        )

        postEvent(event, pid)
    }
}
