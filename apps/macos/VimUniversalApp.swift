import AppKit
@preconcurrency import ApplicationServices
import Carbon.HIToolbox
import OSLog
import SwiftUI
import VimUniversalBridge

private let log = Logger(
    subsystem: "com.balatero.VimUniversal",
    category: "focus"
)

@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate {
    private let controller: FieldSessionController = FieldSessionController()

    private lazy var fieldObserver = FocusedFieldObserver {
        [controller] field in
        do {
            try controller.focusChanged(to: field)
        } catch {
            log.error("Could not start field session: \(error)")
        }
    }

    // TODO: clean up all this focus / keytap stuff and organize it somewhere
    private var keyTap: CFMachPort?

    private func installKeyListener(for pid: pid_t) {
        let keyDownMask = CGEventMask(1) << CGEventType.keyDown.rawValue

        let tap = CGEvent.tapCreateForPid(
            pid: pid,
            place: .headInsertEventTap,
            options: .defaultTap,
            eventsOfInterest: keyDownMask,
            callback: { _, type, event, context in
                guard let context else {
                    return Unmanaged.passUnretained(event)
                }

                // We have to sneak AppDelegate into this callback function via
                // userInfo, because it cannot directly access `self` from here.
                let delegate = Unmanaged<AppDelegate>.fromOpaque(context)
                    .takeUnretainedValue()

                if type == .keyDown,
                    event.getIntegerValueField(.keyboardEventAutorepeat) == 0
                {
                    let keyCode = event.getIntegerValueField(
                        .keyboardEventKeycode
                    )

                    let fieldKey: FieldKey
                    if keyCode == Int64(kVK_Escape) {
                        fieldKey = .escape
                    } else {
                        guard let keyEvent = NSEvent(cgEvent: event),
                            keyEvent.specialKey == nil,
                            keyEvent.modifierFlags.intersection([
                                .command, .control, .option, .shift,
                            ]).isEmpty,
                            let scalars = keyEvent.characters?.unicodeScalars,
                            scalars.count == 1,
                            let scalar = scalars.first
                        else {
                            return Unmanaged.passUnretained(event)
                        }

                        fieldKey = .character(scalar)
                    }

                    // The tap source is installed on the main run loop.
                    let decision = MainActor.assumeIsolated {
                        // TODO: pass through modifiers
                        delegate.controller.handleKey(fieldKey)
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
            log.error("Could not create fixture key tap")
            return
        }

        keyTap = tap
        let source = CFMachPortCreateRunLoopSource(nil, tap, 0)
        CFRunLoopAddSource(CFRunLoopGetMain(), source, .commonModes)
    }

    func applicationShouldTerminateAfterLastWindowClosed(
        _ sender: NSApplication
    ) -> Bool {
        true
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)

        log.notice("started OK")

        let promptKey =
            kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String
        let options = [promptKey: true] as CFDictionary

        guard AXIsProcessTrustedWithOptions(options) else {
            log.notice("Waiting for Accessibility permission")
            return
        }

        fieldObserver.start()

        log.notice("Accessibility trusted: \(AXIsProcessTrusted())")

        let fixtures = NSRunningApplication.runningApplications(
            withBundleIdentifier: "com.balatero.VimUniversal.FieldFixture"
        )

        guard let fixture = fixtures.first else {
            log.notice("Field fixture is not running")
            return
        }

        log.notice("Found field fixture with PID \(fixture.processIdentifier)")

        installKeyListener(for: fixture.processIdentifier)
    }
}

@main
struct VimUniversalApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var appDelegate
    @State private var validationMessage = "Ready to validate"

    var body: some Scene {
        WindowGroup {
            VStack(spacing: 12) {
                Text(rustGreeting())

                Button("Validate sample") {
                    do {
                        let selection = try validateFieldSnapshot(
                            text: "a😀b",
                            selection: Selection(start: 1, length: 2)
                        )

                        validationMessage =
                            "Start: \(selection.start), length: \(selection.length)"
                    } catch {
                        validationMessage = "Invalid snapshot"
                    }
                }

                Button("Invalid sample") {
                    do {
                        _ = try validateFieldSnapshot(
                            text: "abc",
                            selection: Selection(start: 2, length: 2)
                        )

                        validationMessage = "Unexpected success...!"
                    } catch {
                        validationMessage = "Invalid snapshot"
                    }
                }

                Text(validationMessage)

            }
            .padding()
            .frame(width: 400, height: 200)
        }
    }
}
