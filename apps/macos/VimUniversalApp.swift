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
        [controller] key, modifiers, targetPID, event in

        controller.handleKey(
            key,
            modifiers: modifiers,
            targetPID: targetPID,
            event: event
        )
    }

    private let accessibilityPatcher = AccessibilityPatcher()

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

        accessibilityPatcher.start()
        fieldObserver.start()
        keyTap.start()
    }

    func applicationShouldTerminateAfterLastWindowClosed(
        _ sender: NSApplication
    ) -> Bool {
        true
    }

    func applicationWillTerminate(_ notification: Notification) {
        accessibilityPatcher.stop()
        fieldObserver.stop()
        keyTap.stop()
    }
}

@main
struct VimUniversalApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var appDelegate

    var body: some Scene {
        WindowGroup {
            Text("Welcome to Vim app")
                .padding()
                .frame(width: 400, height: 200)
        }
    }
}
