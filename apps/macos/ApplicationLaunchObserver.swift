import AppKit

@MainActor
func whenApplicationFinishesLaunching(
    _ application: NSRunningApplication,
    perform: @escaping @MainActor (NSRunningApplication) -> Void
) -> NSKeyValueObservation? {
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

    return observation
}
