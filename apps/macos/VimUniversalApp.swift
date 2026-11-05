import RustGreeting
import SwiftUI

@main
struct VimUniversalApp: App {
    var body: some Scene {
        WindowGroup {
            Text(rustGreeting())
                .frame(width: 400, height: 200)
        }
    }
}
