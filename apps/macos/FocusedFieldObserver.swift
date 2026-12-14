import AppKit
import Dispatch
import OSLog
import VimUniversalBridge

private let log = Logger(
    subsystem: "com.balatero.VimUniversal",
    category: "focus-observer"
)

private struct FocusedElementReadError: Error {
    let status: AXError
}

private func readFocusedElement(in appElement: AXUIElement)
    throws(FocusedElementReadError)
    -> AXUIElement?
{
    var value: CFTypeRef?
    let status = AXUIElementCopyAttributeValue(
        appElement,
        kAXFocusedUIElementAttribute as CFString,
        &value
    )

    if status == .noValue { return nil }
    guard status == .success else {
        throw FocusedElementReadError(status: status)
    }
    guard let value, CFGetTypeID(value) == AXUIElementGetTypeID() else {
        throw FocusedElementReadError(status: .failure)
    }

    return (value as! AXUIElement)
}

@MainActor
public final class FocusedFieldObserver {
    private let onFocusChanged: (AXFieldAdapter?) -> Void

    private var frontmostApp: NSRunningApplication?
    private var focusObserver: AXObserver?
    private var initialFocusRetry: Task<Void, Never>?

    private let blockedBundleIds: Set<String> = ["com.mitchellh.ghostty"]

    private var pendingLaunchObservation: PendingLaunch?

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

                    log.debug(
                        "AX focus notification pid=\(app.processIdentifier)"
                    )
                    listener.updateFocusedElement(
                        in: AXUIElementCreateApplication(
                            app.processIdentifier
                        )
                    )
                }
            },
            &newObserver
        )

        guard status == .success, let observer = newObserver else {
            log.error(
                "Could not create focus observer: \(status.rawValue) for pid \(app.processIdentifier)"
            )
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
                "Could not subscribe to focus changes: \(subscription.rawValue) on pid \(app.processIdentifier)"
            )
            return
        }

        self.focusObserver = observer

        CFRunLoopAddSource(
            CFRunLoopGetMain(),
            AXObserverGetRunLoopSource(observer),
            .commonModes
        )

        updateFocusedElement(in: appElement, initial: true)
    }

    private func stopObservingFocusedField() {
        initialFocusRetry?.cancel()
        initialFocusRetry = nil
        pendingLaunchObservation = nil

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

    private func retryInitialFocus(in appElement: AXUIElement, pid: pid_t) {
        // Some apps expose focus shortly after activation without sending
        // a focus change notification.
        log.debug("Initial AXFocusedUIElement unavailable, retrying pid=\(pid)")

        initialFocusRetry = Task { [weak self] in
            let clock = ContinuousClock()
            let start = clock.now
            let deadline = start + .milliseconds(50)

            while clock.now < deadline {
                let nextRead = min(clock.now + .milliseconds(10), deadline)

                do {
                    try await clock.sleep(until: nextRead)
                } catch {
                    return
                }

                guard let self, !Task.isCancelled else { return }

                do throws(FocusedElementReadError) {
                    guard let focused = try readFocusedElement(in: appElement)
                    else { continue }

                    let elapsed = Int(
                        start.duration(to: clock.now) / .milliseconds(1)
                    )
                    log.debug(
                        "Initial focus recovered pid=\(pid) elapsedMs=\(elapsed)"
                    )
                    self.onFocusChanged(AXFieldAdapter.fromAXUIElement(focused))
                    return
                } catch {
                    log.error(
                        "Initial focus retry failed pid=\(pid) status=\(error.status.rawValue)"
                    )
                    return
                }
            }

            log.debug("Initial focus retry timed out pid=\(pid)")
        }
    }

    private func updateFocusedElement(
        in containerElement: AXUIElement,
        initial: Bool = false
    ) {
        initialFocusRetry?.cancel()
        let pid = frontmostApp?.processIdentifier ?? 0
        do {
            let focused = try readFocusedElement(in: containerElement)
            if initial, focused == nil {
                retryInitialFocus(in: containerElement, pid: pid)
            }

            onFocusChanged(AXFieldAdapter.fromAXUIElement(focused))
        } catch {
            log.error(
                "Could not read focused element pid=\(pid) status=\(error.status.rawValue)"
            )

            onFocusChanged(nil)
        }
    }

    @objc private func frontmostAppDidChange(_ notification: Notification) {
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
        guard let nextApp else { return }

        if let id = nextApp.bundleIdentifier, blockedBundleIds.contains(id) {
            log.debug("Skipping blocked app pid=\(nextApp.processIdentifier)")
            return
        }

        log.debug(
            "Frontmost pid=\(nextApp.processIdentifier) finishedLaunching=\(nextApp.isFinishedLaunching)"
        )
        pendingLaunchObservation = whenApplicationFinishesLaunching(nextApp) {
            [weak self] app in
            guard let self, self.frontmostApp == app else { return }

            pendingLaunchObservation = nil

            observeFocusedField(in: app)
        }
    }
}
