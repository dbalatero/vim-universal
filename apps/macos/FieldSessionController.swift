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

    // Injected function to post key events
    private let postEvent: (CGEvent, pid_t) -> Void

    // Injected function to read from the clipboard
    private let readClipboard: () -> String?

    // Injected function to write to clipboard
    private let writeClipboard: (String) -> Bool

    public convenience init(
        postEvent: @escaping (CGEvent, pid_t) -> Void = {
            event,
            pid in event.postToPid(pid)
        }
    ) {
        self.init(
            readClipboard: {
                NSPasteboard.general.string(forType: .string)
            },
            writeClipboard: { text in
                let clipboard = NSPasteboard.general
                clipboard.clearContents()

                return clipboard.setString(text, forType: .string)
            },
            postEvent: postEvent
        )
    }

    public init(
        readClipboard: @escaping () -> String?,
        writeClipboard: @escaping (String) -> Bool,
        postEvent: @escaping (CGEvent, pid_t) -> Void,
    ) {
        focused = nil

        self.readClipboard = readClipboard
        self.writeClipboard = writeClipboard
        self.postEvent = postEvent
    }

    public func focusChanged(to field: (any FieldAdapter)?) throws {
        guard let field else {
            if let focused {
                log.debug("Clearing focused field pid=\(focused.processID)")
            }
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
        log.debug(
            "Started field session pid=\(processID) canReadTextAndSelection=\(facts.canReadTextAndSelection) canSetSelection=\(facts.canSetSelection) isPassword=\(facts.isPassword) composition=\(String(describing: facts.composition), privacy: .public)"
        )
    }

    public func handleKey(
        _ key: FieldKey,
        modifiers: KeyModifiers = [],
        targetPID: pid_t,
        event: CGEvent
    )
        -> KeyHandlingDecision
    {
        guard let focused else {
            if case .escape = key {
                log.debug(
                    "Escape passThrough, no focused field targetPID=\(targetPID)"
                )
            }
            return .passThrough
        }
        guard focused.processID == targetPID else {
            if case .escape = key {
                log.debug(
                    "Escape passThrough, PID mismatch targetPID=\(targetPID) focusedPID=\(focused.processID)"
                )
            }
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

            if case .escape = key {
                log.debug(
                    "Escape pid=\(targetPID) modifiers=\(modifiers.rawValue) decision=\(String(describing: response.decision), privacy: .public)"
                )
            }

            Task { @MainActor in
                // Returning to the same field starts a new session.
                guard self.focused?.session === focused.session else {
                    if case .escape = key {
                        log.debug(
                            "Skipping Escape requests, session changed pid=\(targetPID)"
                        )
                    }
                    return
                }

                do {
                    let update = try await self.fulfillPlatformRequests(
                        in: response.update,
                        for: focused
                    )

                    if let failure = update.failure {
                        log.error(
                            "\(keyKind, privacy: .public) failed: \(String(describing: failure), privacy: .public)"
                        )
                    } else if case .escape = key {
                        log.debug(
                            "After Escape pid=\(targetPID) mode=\(String(describing: update.uiState.mode), privacy: .public)"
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
            case .redo: [.maskCommand, .maskShift]
            }
        down.flags = modifiers
        up.flags = modifiers

        postManualEvent(down, field.processID)
        postManualEvent(up, field.processID)

        let latest = await pollForSnapshot(
            in: field,
            timeout: .milliseconds(100),
            interval: .milliseconds(10)
        ) { text, selection in
            selection != originalSelection
                || !text.utf16.elementsEqual(originalText.utf16)
        }

        return .posted(readback: latest)
    }

    private func deleteRange(
        in field: FocusedField,
        start: UInt64,
        length: UInt64,
    ) async -> FieldSnapshotOutcome {
        let outcome = await setSelection(
            in: field,
            start: start,
            length: length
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

        return await pollForSnapshot(
            in: field,
            timeout: .milliseconds(100),
            interval: .milliseconds(10)
        ) { text, selection in
            selection.length == 0
                && !text.utf16.elementsEqual(originalText.utf16)
        }
    }

    private func replacementEvents(for text: [UInt16]) -> [CGEvent]? {
        var events: [CGEvent] = []
        var remaining = text[...]

        let newline: UInt16 = 0x0A
        let tab: UInt16 = 0x09
        let carriageReturn: UInt16 = 0x0D

        // AppKit treats a leading newline or tab as a command and drops the
        // rest of that event. For example, "\ncat" inserts only a newline,
        // so send each leading control character separately.
        //
        // Electron textareas ignored a standalone LF but accepted CR as a
        // newline. Option-Tab tells AppKit to insert a tab instead of moving
        // focus. A CR can still submit a single-line field.
        while let first = remaining.first, first == newline || first == tab {
            let pair =
                first == newline
                ? unicodeKeyEvents(for: [carriageReturn])
                : unicodeKeyEvents(for: [tab], flags: .maskAlternate)

            guard let pair else { return nil }

            events.append(contentsOf: pair)
            remaining = remaining.dropFirst()
        }

        if !remaining.isEmpty {
            // Emit remaining text as one event pair
            guard let pair = unicodeKeyEvents(for: remaining) else {
                return nil
            }

            events.append(contentsOf: pair)
        }

        return events
    }

    private func unicodeKeyEvents(
        for text: ArraySlice<UInt16>,
        flags: CGEventFlags = []
    ) -> [CGEvent]? {
        guard
            let down = CGEvent(
                keyboardEventSource: nil,
                virtualKey: 0,  // we pass 0 because we'll override this key with the unicodeString below
                keyDown: true
            ),
            let up = CGEvent(
                keyboardEventSource: nil,
                virtualKey: 0,
                keyDown: false
            )
        else { return nil }

        down.flags = flags
        up.flags = flags

        // Copy the replacement text in
        text.withUnsafeBufferPointer { buffer in
            for event in [down, up] {
                event.keyboardSetUnicodeString(
                    stringLength: buffer.count,
                    unicodeString: buffer.baseAddress
                )
            }
        }

        return [down, up]
    }

    private func replaceRange(
        in field: FocusedField,
        start: UInt64,
        length: UInt64,
        replacement: [UInt16]
    ) async -> FieldSnapshotOutcome {
        let outcome = await setSelection(
            in: field,
            start: start,
            length: length
        )
        guard case .finished(let readback) = outcome else {
            return field.adapter.readSnapshot()
        }

        guard case .available(_, let selection) = readback,
            !replacement.isEmpty,
            UInt64(exactly: selection.location) == start,
            UInt64(exactly: selection.length) == length
        else { return readback }

        guard focused?.session === field.session else {
            return .targetUnavailable
        }

        guard let events = replacementEvents(for: replacement) else {
            return readback
        }

        for event in events {
            postManualEvent(event, field.processID)
        }

        // We just poll for the caret. Certain replacements do not actually
        // affect the text, for example:
        //
        //   "|abc" and pressing `ra`, would replace the "a" with another "a"
        let expectedCaret = selection.location + replacement.count

        return await pollForSnapshot(
            in: field,
            timeout: .milliseconds(100),
            interval: .milliseconds(10)
        ) { _, selection in
            selection.length == 0 && selection.location == expectedCaret
        }
    }

    private func setFocused(_ field: FocusedField?) {
        focused = field
        statusline.update(nil)
    }

    private func setSelection(
        in field: FocusedField,
        start: UInt64,
        length: UInt64
    ) async -> SelectionChangeOutcome {
        guard focused?.session === field.session else {
            return .finished(readback: .targetUnavailable)
        }

        let outcome = field.adapter.setSelection(
            atUTF16Start: start,
            withUTF16Length: length
        )
        guard case .finished(let readback) = outcome else { return outcome }

        // Slack can briefly report the old selection after a successful write.
        let latest = await pollForSnapshot(
            in: field,
            startingWith: readback,
            timeout: .milliseconds(50),
            interval: .milliseconds(2)
        ) { _, selection in
            selection.location == start && selection.length == length
        }

        return .finished(readback: latest)
    }

    private func pollForSnapshot(
        in field: FocusedField,
        startingWith initial: FieldSnapshotOutcome? = nil,
        timeout: Duration,
        interval: Duration,
        until satisfied: (String, NSRange) -> Bool
    ) async -> FieldSnapshotOutcome {
        guard focused?.session === field.session else {
            return .targetUnavailable
        }

        let clock = ContinuousClock()
        let deadline = clock.now.advanced(by: timeout)
        var latest = initial ?? field.adapter.readSnapshot()

        while case .available(let text, let selection) = latest,
            !satisfied(text, selection),
            clock.now < deadline
        {
            let nextRead = min(clock.now.advanced(by: interval), deadline)
            do {
                try await clock.sleep(until: nextRead)
            } catch {
                return .acquisitionFailed
            }

            guard focused?.session === field.session else {
                return .targetUnavailable
            }
            latest = field.adapter.readSnapshot()
        }

        return latest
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

                    pendingUpdates.append(
                        try field.session.replyToSnapshot(
                            sessionId: sessionId,
                            operationId: operationId,
                            outcome: snapshot
                        )
                    )
                case .highlightRange(let sessionId, let start, let length):
                    log.debug(
                        "HighlightRange session=\(sessionId) utf16Start=\(start) utf16Length=\(length)"
                    )
                case .setSelection(
                    let sessionId,
                    let operationId,
                    let start,
                    let length
                ):
                    let outcome = await setSelection(
                        in: field,
                        start: start,
                        length: length
                    )
                    let update = try field.session.replyToSelectionChange(
                        sessionId: sessionId,
                        operationId: operationId,
                        outcome: outcome
                    )

                    guard focused?.session === field.session else {
                        return update
                    }

                    pendingUpdates.append(update)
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
                case .replaceRange(
                    let sessionId,
                    let operationId,
                    let utf16Start,
                    let utf16Length,
                    let replacement
                ):
                    let readback = await replaceRange(
                        in: field,
                        start: utf16Start,
                        length: utf16Length,
                        replacement: replacement
                    )

                    let update = try field.session.replyToReplacement(
                        sessionId: sessionId,
                        operationId: operationId,
                        outcome: readback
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
                case .readClipboard(let sessionId, let operationId):
                    let update = try field.session.replyToClipboardRead(
                        sessionId: sessionId,
                        operationId: operationId,
                        text: readClipboard(),
                    )

                    guard self.focused?.session === field.session else {
                        return update
                    }

                    pendingUpdates.append(update)
                case .writeClipboard(let sessionId, let operationId, let text):
                    let success = writeClipboard(text)

                    if !success {
                        log.error("Failed to write to the system clipboard")
                    }

                    let update = try field.session.replyToClipboardWrite(
                        sessionId: sessionId,
                        operationId: operationId,
                        success: success
                    )

                    guard self.focused?.session === field.session else {
                        return update
                    }

                    pendingUpdates.append(update)
                }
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
