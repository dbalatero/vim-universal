import AppKit
import Carbon.HIToolbox
import OSLog

let manualEventMarker: Int64 = 0x5649_4D55  // "VIMU"

private let log = Logger(
    subsystem: "com.balatero.VimUniversal",
    category: "keytap"
)

private func fieldKey(from event: CGEvent) -> FieldKey? {
    if event.getIntegerValueField(.keyboardEventKeycode) == Int64(kVK_Escape) {
        return .escape
    }

    guard let keyEvent = NSEvent(cgEvent: event),
        keyEvent.specialKey == nil
    else { return nil }

    // Preserve Shift in the character and report Control separately to Rust.
    //
    // Using charactersIgnoringModifiers lets us grab the pure character
    // regardless of ctrl/alt/meta modifiers held.
    //
    // Key           characters    charactersIgnoringModifiers
    // r             "r"           "r"
    // Shift-R       "R"           "R"
    // Ctrl-R        U+0012        "r"
    // Ctrl-Shift-R  U+0012        "R"
    guard let scalars = keyEvent.charactersIgnoringModifiers?.unicodeScalars,
        scalars.count == 1, let scalar = scalars.first
    else { return nil }

    return .character(scalar)
}

private func keyModifiers(from flags: CGEventFlags) -> KeyModifiers {
    var modifiers: KeyModifiers = []

    if flags.contains(.maskShift) { modifiers.insert(.shift) }
    if flags.contains(.maskControl) { modifiers.insert(.control) }
    if flags.contains(.maskAlternate) { modifiers.insert(.alt) }
    if flags.contains(.maskCommand) { modifiers.insert(.meta) }

    return modifiers
}

@MainActor
public final class SessionKeyTap {
    public typealias KeyHandler = (FieldKey, KeyModifiers, pid_t, CGEvent) ->
        KeyHandlingDecision

    private let onKey: KeyHandler
    private var tapHandle: CFMachPort?

    public init(onKey: @escaping KeyHandler) {
        self.onKey = onKey
    }

    func handleEvent(_ event: CGEvent) -> KeyHandlingDecision {
        // Let our own shortcuts and backspaces reach the host.
        let marker = event.getIntegerValueField(.eventSourceUserData)
        if marker == manualEventMarker {
            if event.getIntegerValueField(.keyboardEventKeycode)
                == Int64(kVK_Escape)
            {
                log.debug("Escape passThrough, manual event marker")
            }
            return .passThrough
        }

        guard event.type == .keyDown, let key = fieldKey(from: event) else {
            return .passThrough
        }

        let rawPID = event.getIntegerValueField(.eventTargetUnixProcessID)
        guard let targetPID = pid_t(exactly: rawPID), targetPID > 0 else {
            if case .escape = key {
                log.debug("Escape passThrough, invalid targetPID=\(rawPID)")
            }
            return .passThrough
        }

        return onKey(key, keyModifiers(from: event.flags), targetPID, event)
    }

    public func start() {
        // Prevent calling this function twice
        guard tapHandle == nil else { return }

        let keyDownMask = CGEventMask(1) << CGEventType.keyDown.rawValue

        let tap = CGEvent.tapCreate(
            tap: .cgAnnotatedSessionEventTap,
            place: .headInsertEventTap,
            options: .defaultTap,
            eventsOfInterest: keyDownMask,
            callback: { _, type, event, context in
                guard let context else {
                    return Unmanaged.passUnretained(event)
                }

                // We have to sneak AppDelegate into this callback function via
                // userInfo, because it cannot directly access `self` from here.
                let sessionKeyTap = Unmanaged<SessionKeyTap>.fromOpaque(context)
                    .takeUnretainedValue()

                if type == .tapDisabledByTimeout
                    || type == .tapDisabledByUserInput
                {
                    if let tap = sessionKeyTap.tapHandle {
                        CGEvent.tapEnable(tap: tap, enable: true)

                        let reason =
                            type == .tapDisabledByTimeout
                            ? "timeout" : "user input"
                        log.notice(
                            "Re-enabled the keyboard tap after \(reason, privacy: .public)"
                        )
                    }

                    return Unmanaged.passUnretained(event)
                }

                // The tap source is installed on the main run loop.
                let decision = MainActor.assumeIsolated {
                    sessionKeyTap.handleEvent(event)
                }

                switch decision {
                case .consume, .deferInput:
                    return nil
                case .passThrough:
                    return Unmanaged.passUnretained(event)
                }
            },
            userInfo: Unmanaged.passUnretained(self).toOpaque(),
        )

        guard let tap else {
            log.error("Could not create key tap")
            return
        }

        tapHandle = tap
        let source = CFMachPortCreateRunLoopSource(nil, tap, 0)
        CFRunLoopAddSource(CFRunLoopGetMain(), source, .commonModes)
    }

    public func stop() {
        guard let tap = tapHandle else { return }

        CFMachPortInvalidate(tap)
        tapHandle = nil
    }
}
