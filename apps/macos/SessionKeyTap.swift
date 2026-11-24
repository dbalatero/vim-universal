import AppKit
import Carbon.HIToolbox
import OSLog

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

    let modifiers: NSEvent.ModifierFlags = [
        .command, .control, .option, .shift,
    ]
    guard keyEvent.modifierFlags.intersection(modifiers).isEmpty else {
        return nil
    }

    guard let scalars = keyEvent.characters?.unicodeScalars,
        scalars.count == 1, let scalar = scalars.first
    else { return nil }

    return .character(scalar)
}

@MainActor
public final class SessionKeyTap {
    public typealias KeyHandler = (FieldKey, KeyModifiers, pid_t) ->
        KeyHandlingDecision

    private let onKey: KeyHandler
    private var tapHandle: CFMachPort?

    public init(onKey: @escaping KeyHandler) {
        self.onKey = onKey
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

                if type == .keyDown,
                    event.getIntegerValueField(.keyboardEventAutorepeat) == 0
                {
                    guard let key = fieldKey(from: event) else {
                        return Unmanaged.passUnretained(event)
                    }

                    let rawPID = event.getIntegerValueField(
                        .eventTargetUnixProcessID
                    )
                    guard let targetPID = pid_t(exactly: rawPID), targetPID > 0
                    else {
                        return Unmanaged.passUnretained(event)
                    }

                    // The tap source is installed on the main run loop.
                    let decision = MainActor.assumeIsolated {
                        // TODO: pass through modifiers
                        let modifiers: KeyModifiers = []

                        return sessionKeyTap.onKey(key, modifiers, targetPID)
                    }

                    // If we decide to consume the key, don't allow the key press
                    // through to macOS
                    if decision == .consume { return nil }
                }

                return Unmanaged.passUnretained(event)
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
