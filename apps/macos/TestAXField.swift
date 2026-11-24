import AppKit
import ApplicationServices
import XCTest

extension XCTestCase {
    @nonobjc func testAXField(
        _ text: String,
        multiline: Bool = false,
        secure: Bool = false,
        selection: NSRange = NSRange(location: 0, length: 0),
        isolation: isolated (any Actor)? = #isolation
    ) async throws -> (element: AXUIElement, editor: NSTextView) {
        precondition(
            !(multiline && secure),
            "Secure text fields are single-line"
        )
        let title = UUID().uuidString
        let window = await MainActor.run {
            let app = NSApplication.shared
            if !app.isRunning { app.finishLaunching() }

            let window = NSWindow(
                contentRect: NSRect(x: 0, y: 0, width: 240, height: 60),
                styleMask: [.titled],
                backing: .buffered,
                defer: false
            )
            window.isReleasedWhenClosed = false
            window.title = title

            let field: NSView
            if multiline {
                let view = NSTextView()
                view.string = text
                field = view
            } else if secure {
                field = NSSecureTextField(string: text)
            } else {
                field = NSTextField(string: text)
            }
            field.frame = NSRect(x: 10, y: 10, width: 200, height: 24)
            window.contentView?.addSubview(field)
            window.orderFront(nil)
            window.makeFirstResponder(field)
            return window
        }
        addTeardownBlock {
            await MainActor.run { window.close() }
        }

        let editor = try await MainActor.run {
            let editor = try XCTUnwrap(window.firstResponder as? NSTextView)
            editor.setSelectedRange(selection)
            return editor
        }

        // The main run loop must be free to answer our AX queries.
        let role = multiline ? kAXTextAreaRole : kAXTextFieldRole
        return (
            try await Self.textField(inWindowTitled: title, role: role), editor
        )
    }

    @concurrent
    private static func textField(inWindowTitled title: String, role: String)
        async throws -> sending AXUIElement
    {
        func attribute(_ name: String, of element: AXUIElement) throws
            -> CFTypeRef
        {
            var value: CFTypeRef?
            let status = AXUIElementCopyAttributeValue(
                element,
                name as CFString,
                &value
            )
            guard status == .success else {
                throw NSError(
                    domain: "AXFieldAdapterTests",
                    code: Int(status.rawValue),
                    userInfo: [
                        NSLocalizedDescriptionKey: "Reading \(name): \(status)"
                    ]
                )
            }
            return try XCTUnwrap(value)
        }

        let app = AXUIElementCreateApplication(getpid())
        let windows = try XCTUnwrap(
            try attribute(kAXWindowsAttribute, of: app) as? [AXUIElement]
        )
        let window = try XCTUnwrap(
            windows.first {
                (try? attribute(kAXTitleAttribute, of: $0) as? String) == title
            }
        )
        let children = try XCTUnwrap(
            try attribute(kAXChildrenAttribute, of: window) as? [AXUIElement]
        )
        return try XCTUnwrap(
            children.first {
                (try? attribute(kAXRoleAttribute, of: $0) as? String) == role
            }
        )
    }
}
