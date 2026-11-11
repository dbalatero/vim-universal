import AppKit
import RustGreeting
import RustMotion
import SwiftUI

final class AppDelegate: NSObject, NSApplicationDelegate {
    func applicationShouldTerminateAfterLastWindowClosed(
        _ sender: NSApplication
    ) -> Bool {
        true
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
