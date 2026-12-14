import AppKit

private final class CursorView: NSView {
    var block = CGRect.zero

    override func draw(_ dirtyRect: NSRect) {
        NSColor(
            srgbRed: 129 / 255,
            green: 175 / 255,
            blue: 250 / 255,
            alpha: 0.38
        ).setFill()
        block.fill()
    }
}

@MainActor
final class FieldBlockCursor {
    private let panel: NSPanel
    private let cursor = CursorView()
    private var tracking: Task<Void, Never>?

    init() {
        panel = NSPanel(
            contentRect: .zero,
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: false
        )
        panel.backgroundColor = .clear
        panel.isOpaque = false
        panel.hasShadow = false
        panel.ignoresMouseEvents = true
        panel.hidesOnDeactivate = false
        panel.level = .floating
        panel.contentView = cursor
    }

    func track(_ adapter: AXFieldAdapter) {
        tracking?.cancel()
        let reader = adapter.cursorReader
        tracking = Task { [weak self] in
            // Update immediately on key completion. Also follow clicks,
            // scrolling and window movement while no keys are being pressed.
            while !Task.isCancelled, self != nil {
                let bounds = await reader.bounds()
                guard !Task.isCancelled else { return }
                self?.display(bounds)
                try? await Task.sleep(for: .milliseconds(125))
            }
        }
    }

    func hide() {
        tracking?.cancel()
        tracking = nil
        panel.orderOut(nil)
    }

    private func display(_ bounds: CGRect?) {
        guard let bounds else {
            panel.orderOut(nil)
            return
        }

        // The panel uses whole points. Only tint the character itself,
        // preserving fractional edges on narrow letters and punctuation.
        let frame = bounds.integral
        let block = bounds.offsetBy(dx: -frame.minX, dy: -frame.minY)
        if cursor.block != block {
            cursor.block = block
            cursor.needsDisplay = true
        }
        if frame != panel.frame {
            panel.setFrame(frame, display: true)
        }
        if !panel.isVisible { panel.orderFrontRegardless() }
    }
}
