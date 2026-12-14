import AppKit

// Keep the app alive until we remove its launch observer. AppKit can crash
// if NSRunningApplication starts deallocating while KVO is still registered.
final class PendingLaunch {
    private let application: NSRunningApplication
    private let observation: NSKeyValueObservation

    fileprivate init(
        application: NSRunningApplication,
        observation: NSKeyValueObservation
    ) {
        self.application = application
        self.observation = observation
    }

    deinit {
        withExtendedLifetime(application) {
            observation.invalidate()
        }
    }
}

@MainActor
func whenApplicationFinishesLaunching(
    _ application: NSRunningApplication,
    perform: @escaping @MainActor (NSRunningApplication) -> Void
) -> PendingLaunch? {
    if application.isFinishedLaunching {
        perform(application)
        return nil
    }

    let observation = application.observe(
        \.isFinishedLaunching,
        options: [
            // ensure we fire the fn at least once in case it finished launching between
            // the isFinishedLaunching check above and this observer being ready
            .initial,

            // Ensure we get `newValue` back in `change`
            .new,
        ]
    ) { app, change in
        guard change.newValue == true else { return }

        Task { @MainActor in
            perform(app)
        }
    }

    return PendingLaunch(application: application, observation: observation)
}
