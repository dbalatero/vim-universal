import AppKit
import Dispatch
import OSLog

private let log = Logger(
    subsystem: "com.balatero.VimUniversal", category: "focus-observer")

private struct FocusedElementReadError: Error {
    let status: AXError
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

@MainActor
public final class FocusedFieldObserver {
    private let onFocusChanged: (AXFieldAdapter?) -> Void

    private var frontmostApp: NSRunningApplication?
    private var focusObserver: AXObserver?

    public init(onFocusChanged: @escaping (AXFieldAdapter?) -> Void) {
        self.onFocusChanged = onFocusChanged
    }

    public func start() {
        NSWorkspace.shared.notificationCenter.addObserver(
            self,
            selector: #selector(frontmostAppDidChange(_:)),
            name: NSWorkspace.didActivateApplicationNotification,
            object: nil
        )

        refreshFrontmostApp()
    }

    public func stop() {
        NSWorkspace.shared.notificationCenter.removeObserver(
            self,
            name: NSWorkspace.didActivateApplicationNotification,
            object: nil
        )

        stopObservingFocusedField()
        frontmostApp = nil
        onFocusChanged(nil)
    }

    private func observeFocusedField(in app: NSRunningApplication) {
        var newObserver: AXObserver?

        let status = AXObserverCreate(
            app.processIdentifier,
            { observer, _, _, context in
                guard let context else { return }

                let listener = Unmanaged<FocusedFieldObserver>.fromOpaque(
                    context
                )
                .takeUnretainedValue()

                MainActor.assumeIsolated {
                    guard listener.focusObserver === observer,
                        let app = listener.frontmostApp
                    else { return }

                    listener.updateFocusedElement(
                        in: AXUIElementCreateApplication(
                            app.processIdentifier))
                }
            },
            &newObserver
        )

        guard status == .success, let observer = newObserver else {
            log.error("Could not fixture focus observer: \(status.rawValue)")
            return
        }

        let appElement = AXUIElementCreateApplication(app.processIdentifier)
        let subscription = AXObserverAddNotification(
            observer,
            appElement,
            kAXFocusedUIElementChangedNotification as CFString,
            Unmanaged.passUnretained(self).toOpaque()
        )
        guard subscription == .success else {
            log.error(
                "Could not subscribe to focus changes: \(subscription.rawValue)"
            )
            return
        }

        self.focusObserver = observer

        CFRunLoopAddSource(
            CFRunLoopGetMain(),
            AXObserverGetRunLoopSource(observer),
            .commonModes
        )

        updateFocusedElement(in: appElement)
    }

    private func stopObservingFocusedField() {
        guard let observer = focusObserver else { return }
        focusObserver = nil

        CFRunLoopRemoveSource(
            CFRunLoopGetMain(),
            AXObserverGetRunLoopSource(observer),
            .commonModes
        )

        if let app = frontmostApp {
            let element = AXUIElementCreateApplication(app.processIdentifier)

            AXObserverRemoveNotification(
                observer,
                element,
                kAXFocusedUIElementChangedNotification as CFString
            )
        }
    }

    private func updateFocusedElement(in containerElement: AXUIElement) {
        let focused: AXUIElement?
        do {
            focused = try readFocusedElement(in: containerElement)
        } catch {
            log.error(
                "Could not read focused element: \(error.status.rawValue)")
            focused = nil
        }

        logFocusedElement(focused)
        onFocusChanged(AXFieldAdapter.fromAXUIElement(focused))
    }

    @objc private func frontmostAppDidChange(_ notification: Notification) {
        log.notice("Frontmost app changed!")
        refreshFrontmostApp()
    }

    private func refreshFrontmostApp() {
        let nextApp = NSWorkspace.shared.frontmostApplication

        if nextApp?.processIdentifier == frontmostApp?.processIdentifier,
            focusObserver != nil
        {
            return
        }

        stopObservingFocusedField()
        onFocusChanged(nil)

        frontmostApp = nextApp
        if let nextApp {
            observeFocusedField(in: nextApp)
        }
    }
}
