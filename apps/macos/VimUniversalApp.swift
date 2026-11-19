import AppKit
@preconcurrency import ApplicationServices
import OSLog
import SwiftUI
import VimUniversalBridge

private let log = Logger(
    subsystem: "com.balatero.VimUniversal", category: "focus")

private struct FocusedElementReadError: Error {
    let status: AXError
}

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

private func readFocusedElement(in fixtureApp: AXUIElement)
    throws(FocusedElementReadError)
    -> AXUIElement?
{
    var value: CFTypeRef?
    let status = AXUIElementCopyAttributeValue(
        fixtureApp, kAXFocusedUIElementAttribute as CFString, &value)

    if status == .noValue { return nil }
    guard status == .success else {
        throw FocusedElementReadError(status: status)
    }
    guard let value, CFGetTypeID(value) == AXUIElementGetTypeID() else {
        throw FocusedElementReadError(status: .failure)
    }

    return (value as! AXUIElement)
}

private func logFocusedElement(_ focusedElement: AXUIElement?) {
    guard let focusedElement else {
        log.notice("Fixture focus cleared")
        return
    }

    var roleValue: CFTypeRef?
    let roleStatus = AXUIElementCopyAttributeValue(
        focusedElement, kAXRoleAttribute as CFString, &roleValue)

    guard roleStatus == .success, let role = roleValue as? String else {
        log.notice(
            "Could not read focused element role: \(roleStatus.rawValue)")
        return
    }

    var labelValue: CFTypeRef?
    let labelStatus = AXUIElementCopyAttributeValue(
        focusedElement, kAXDescriptionAttribute as CFString, &labelValue)

    if labelStatus == .success, let label = labelValue as? String {
        log.notice(
            "Focused element: \(role, privacy: .public) (\(label, privacy: .public))"
        )
    } else {
        log.notice("Focused element: \(role, privacy: .public)")
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    private var fixtureFocusObserver: AXObserver?
    private var currentFocusedElement: AXUIElement?

    private func updateFocusedElement(in fixtureApp: AXUIElement) {
        do {
            let focused = try readFocusedElement(in: fixtureApp)
            if let currentFocusedElement, let focused {
                guard !CFEqual(currentFocusedElement, focused) else { return }
            } else if currentFocusedElement == nil && focused == nil {
                return
            }

            currentFocusedElement = focused
            logFocusedElement(focused)
        } catch {
            log.error(
                "Could not read focused element: \(error.status.rawValue)")
        }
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

        let fixtures = NSRunningApplication.runningApplications(
            withBundleIdentifier: "com.balatero.VimUniversal.FieldFixture")

        guard let fixture = fixtures.first else {
            log.notice("Field fixture is not running")
            return
        }

        log.notice("Found field fixture with PID \(fixture.processIdentifier)")

        let status = AXObserverCreate(
            fixture.processIdentifier,
            { _, element, _, context in
                guard let context else { return }
                var pid: pid_t = 0
                let pidStatus = AXUIElementGetPid(element, &pid)
                guard pidStatus == .success else {
                    log.error(
                        "Could not read fixture PID: \(pidStatus.rawValue)")
                    return
                }

                let delegate = Unmanaged<AppDelegate>.fromOpaque(context)
                    .takeUnretainedValue()
                delegate.updateFocusedElement(
                    in: AXUIElementCreateApplication(pid))
            }, &fixtureFocusObserver)

        guard status == .success, let observer = fixtureFocusObserver else {
            log.error(
                "Could not create fixture focus observer: \(status.rawValue)")
            return
        }

        let fixtureApp = AXUIElementCreateApplication(fixture.processIdentifier)
        let subscription = AXObserverAddNotification(
            observer, fixtureApp,
            kAXFocusedUIElementChangedNotification as CFString,
            Unmanaged.passUnretained(self).toOpaque())

        guard subscription == .success else {
            log.error(
                "Could not subscribe to focus changes: \(subscription.rawValue)"
            )
            return
        }

        CFRunLoopAddSource(
            CFRunLoopGetMain(), AXObserverGetRunLoopSource(observer),
            .commonModes)

        updateFocusedElement(in: fixtureApp)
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
