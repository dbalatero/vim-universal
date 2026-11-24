import AppKit

@main
@MainActor
final class FieldFixture: NSObject, NSApplicationDelegate {
    private let fieldFont = NSFont.systemFont(ofSize: NSFont.systemFontSize)

    private let single = NSTextField()
    private let second = NSTextField()
    private let password = NSSecureTextField()
    private let multiline = NSTextView()
    private let readOnly = NSTextView()

    private let witness = NSTextField(wrappingLabelWithString: "")
    private var clickThroughCount = 0
    private let window = NSWindow(
        contentRect: NSRect(x: 0, y: 0, width: 520, height: 580),
        styleMask: [.titled, .closable, .miniaturizable],
        backing: .buffered,
        defer: false
    )

    static func main() {
        let app = NSApplication.shared
        let delegate = FieldFixture()
        app.delegate = delegate
        app.setActivationPolicy(.regular)

        withExtendedLifetime(delegate) { app.run() }
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        installMenu()
        window.title = "Vim Universal Field Fixture"
        window.isReleasedWhenClosed = false

        let stack = NSStackView()
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 6

        guard let content = window.contentView else { return }
        content.addSubview(stack)
        stack.translatesAutoresizingMaskIntoConstraints = false
        NSLayoutConstraint.activate([
            stack.leadingAnchor.constraint(
                equalTo: content.leadingAnchor,
                constant: 20
            ),
            stack.trailingAnchor.constraint(
                equalTo: content.trailingAnchor,
                constant: -20
            ),
            stack.topAnchor.constraint(
                equalTo: content.topAnchor,
                constant: 20
            ),
        ])

        func add(_ title: String, control: NSView, container: NSView? = nil) {
            let view = container ?? control
            control.setAccessibilityLabel(title)

            stack.addArrangedSubview(NSTextField(labelWithString: title))
            stack.addArrangedSubview(view)
            view.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive =
                true
            stack.setCustomSpacing(12, after: view)
        }

        for field in [single, second, password] {
            field.font = fieldFont
        }
        readOnly.isEditable = false

        add("Single line", control: single)

        // Put the left side under the statusline and keep the count visible to its right.
        let clickThrough = NSButton(
            title: "Clicks received: 0",
            target: self,
            action: #selector(recordClick(_:))
        )
        stack.setCustomSpacing(4, after: single)
        stack.addArrangedSubview(clickThrough)
        clickThrough.widthAnchor.constraint(equalTo: stack.widthAnchor)
            .isActive = true

        add(
            "Multiline",
            control: multiline,
            container: scrollView(for: multiline, height: 84)
        )
        add("Second field", control: second)
        add(
            "Read only",
            control: readOnly,
            container: scrollView(for: readOnly, height: 48)
        )
        add("Password", control: password)

        stack.addArrangedSubview(
            NSButton(
                title: "Reset fields",
                target: self,
                action: #selector(reset)
            )
        )
        stack.addArrangedSubview(witness)
        witness.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive =
            true
        witness.maximumNumberOfLines = 3

        window.center()
        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
        reset()
    }

    private func scrollView(for text: NSTextView, height: CGFloat)
        -> NSScrollView
    {
        let scroll = NSScrollView()
        scroll.borderType = .bezelBorder
        scroll.hasVerticalScroller = true
        scroll.documentView = text

        text.isRichText = false
        text.font = fieldFont
        text.textContainerInset = NSSize(width: 8, height: 8)
        text.textContainer?.lineFragmentPadding = 0
        text.isSelectable = true
        text.allowsUndo = text.isEditable

        text.isVerticallyResizable = true
        text.autoresizingMask = [.width]
        text.textContainer?.widthTracksTextView = true
        scroll.heightAnchor.constraint(equalToConstant: height).isActive = true

        return scroll
    }

    @objc private func recordClick(_ sender: NSButton) {
        clickThroughCount += 1
        sender.title = "Clicks received: \(clickThroughCount)"
    }

    @objc private func reset() {
        window.makeFirstResponder(nil)

        single.stringValue = "a😀i"
        multiline.string = "First line\nFind another i here.\nLast line."
        second.stringValue = "Another focus target"
        readOnly.string = "Select and copy this text."
        password.stringValue = "fixture"

        for text in [multiline, readOnly] {
            text.setSelectedRange(NSRange(location: 0, length: 0))
        }
        window.undoManager?.removeAllActions()

        window.makeFirstResponder(single)
        (single.currentEditor() as? NSTextView)?.setSelectedRange(
            NSRange(location: 1, length: 0)
        )
    }

    func applicationDidUpdate(_ notification: Notification) {
        let report: String
        if let editor = window.firstResponder as? NSTextView {
            if editor === password.currentEditor() {
                report = "Password · hidden"
            } else if let name = publicFieldName(for: editor) {
                let range = editor.selectedRange()
                report =
                    "\(name) · UTF-16 (\(range.location), \(range.length))\n\(editor.string)"
            } else {
                report = "No fixture field focused"
            }
        } else {
            report = "No fixture field focused"
        }

        if witness.stringValue != report { witness.stringValue = report }
    }

    private func publicFieldName(for editor: NSTextView) -> String? {
        if editor === single.currentEditor() { return "Single line" }
        if editor === second.currentEditor() { return "Second field" }
        if editor === multiline { return "Multiline" }
        if editor === readOnly { return "Read only" }
        return nil
    }

    private func installMenu() {
        let bar = NSMenu()

        func submenu(_ title: String) -> NSMenu {
            let item = NSMenuItem()
            bar.addItem(item)
            let menu = NSMenu(title: title)
            item.submenu = menu
            return menu
        }

        submenu("Field Fixture").addItem(
            withTitle: "Quit Field Fixture",
            action: #selector(NSApplication.terminate(_:)),
            keyEquivalent: "q"
        )

        let edit = submenu("Edit")
        for (title, action, key) in [
            ("Undo", "undo:", "z"), ("Redo", "redo:", "Z"),
            ("Cut", "cut:", "x"),
            ("Copy", "copy:", "c"), ("Paste", "paste:", "v"),
            ("Select All", "selectAll:", "a"),
        ] {
            edit.addItem(
                withTitle: title,
                action: Selector(action),
                keyEquivalent: key
            )
        }

        NSApp.mainMenu = bar
    }

    func applicationShouldTerminateAfterLastWindowClosed(
        _ sender: NSApplication
    ) -> Bool { true }
}
