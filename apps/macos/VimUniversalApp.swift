import AppKit
@preconcurrency import ApplicationServices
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

    private lazy var keyTap = SessionKeyTap {
        [controller] key, modifiers, targetPID in

        controller.handleKey(key, modifiers: modifiers, targetPID: targetPID)
    }

    func applicationWillTerminate(_ notification: Notification) {
        fieldObserver.stop()
        keyTap.stop()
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

        log.notice("Accessibility trusted: \(AXIsProcessTrusted())")

        fieldObserver.start()
        keyTap.start()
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
