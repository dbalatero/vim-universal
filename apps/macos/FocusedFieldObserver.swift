import AppKit
import Dispatch
import OSLog

private let log = Logger(
    subsystem: "com.balatero.VimUniversal", category: "focus-observer")

@MainActor
public final class FocusedFieldObserver {
    private let onFocusChanged: (AXFieldAdapter?) -> Void

    private var frontmostApp: NSRunningApplication?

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
    }

    @objc private func frontmostAppDidChange(_ notification: Notification) {
        log.notice("Frontmost app changed!")
        refreshFrontmostApp()
    }

    private func refreshFrontmostApp() {
        frontmostApp = NSWorkspace.shared.frontmostApplication
    }
}
