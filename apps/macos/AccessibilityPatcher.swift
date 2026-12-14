import AppKit
import ApplicationServices
import OSLog

private let log = Logger(
    subsystem: "com.balatero.VimUniversal",
    category: "accessibility-patcher"
)

@MainActor
public final class AccessibilityPatcher {
    private var observation: NSKeyValueObservation?
    private var previousPIDs: Set<pid_t> = []

    private let patchQueue = DispatchQueue(
        label: "com.balatero.VimUniversal.accessibility-patcher",
        qos: .utility
    )

    private var pendingLaunchObservations: [pid_t: PendingLaunch] = [:]

    func start() {
        observation = NSWorkspace.shared.observe(
            \.runningApplications,
            options: [.initial]
        ) { [weak self] _, _ in
            Task { @MainActor [weak self] in
                self?.handleRunningApplicationsChanged(
                    NSWorkspace.shared.runningApplications
                )
            }
        }
    }

    func stop() {
        pendingLaunchObservations.removeAll()
        observation?.invalidate()
        observation = nil

        previousPIDs.removeAll()
    }

    private func handleRunningApplicationsChanged(
        _ applications: [NSRunningApplication]
    ) {
        // Don't run if we've called stop() already
        guard observation != nil else { return }

        let currentPIDs: Set<pid_t> = Set(
            applications
                .filter { $0.activationPolicy != .prohibited }
                .map { $0.processIdentifier }
        )

        let newPIDs = currentPIDs.subtracting(previousPIDs)
        let removedPIDs = previousPIDs.subtracting(currentPIDs)

        for pid in removedPIDs {
            pendingLaunchObservations[pid] = nil
        }

        previousPIDs = currentPIDs

        for app in applications where newPIDs.contains(app.processIdentifier) {
            let pid = app.processIdentifier

            pendingLaunchObservations[pid] = whenApplicationFinishesLaunching(
                app
            ) { [weak self] _ in
                guard let self, self.previousPIDs.contains(pid) else { return }

                self.pendingLaunchObservations[pid] = nil

                patchQueue.async {
                    Self.patchApplication(pid)
                }
            }
        }
    }

    // Opt this method out of the @MainActor isolation, and make it static so
    // we don't need to capture `self` here.
    //
    // This method can take up to 250ms (blocking) to run while
    // communicating with other processes, which is why we want it to run on
    // the `patchQueue` separate from the MainActor thread.
    private nonisolated static func patchApplication(_ pid: pid_t) {
        let app = AXUIElementCreateApplication(pid)

        // Force Electron support
        let manualStatus = AXUIElementSetAttributeValue(
            app,
            "AXManualAccessibility" as CFString,
            kCFBooleanTrue
        )

        // Chromium
        let enhancedStatus = AXUIElementSetAttributeValue(
            app,
            "AXEnhancedUserInterface" as CFString,
            kCFBooleanTrue
        )

        // Many apps implement neither of these optional attributes.
        let expected: [AXError] = [
            .success, .attributeUnsupported, .notImplemented,
        ]
        let failed =
            !expected.contains(manualStatus)
            || !expected.contains(enhancedStatus)
        log.log(
            level: failed ? .error : .debug,
            "pid \(pid): AXManualAccessibility=\(manualStatus.rawValue), AXEnhancedUserInterface=\(enhancedStatus.rawValue)"
        )
    }
}
