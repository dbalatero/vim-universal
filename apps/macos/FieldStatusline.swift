import Combine
import OSLog
import SwiftUI

private let log = Logger(
    subsystem: "com.balatero.VimUniversal",
    category: "controller"
)

@MainActor
final class StatuslineModel: ObservableObject {
    @Published var uiState: SessionUiState?
}

private struct StatuslineView: View {
    @ObservedObject var model: StatuslineModel

    var body: some View {
        Group {
            if let state = model.uiState {
                HStack(spacing: 6) {
                    Text(modeLabel(for: state.mode))

                    if !state.pendingInput.isEmpty {
                        Text(verbatim: state.pendingInput)
                    }
                }
                .font(.system(.caption, design: .monospaced))
                .padding(.horizontal, 8)
            }
        }
        .frame(width: 160, height: 24)
    }

    private func modeLabel(for mode: SessionMode) -> String {
        switch mode {
        case .normal: "NORMAL"
        // in practice, never shown since we hide on insert:
        case .insert: "INSERT"
        }
    }
}

@MainActor
final class FieldStatusline {
    private let model = StatuslineModel()
    private let panel: NSPanel

    init() {
        panel = NSPanel(
            contentRect: NSRect(x: 0, y: 0, width: 160, height: 24),
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: false
        )

        panel.ignoresMouseEvents = true
        panel.hidesOnDeactivate = false
        panel.level = .floating
        panel.contentView = NSHostingView(
            rootView: StatuslineView(model: model)
        )
    }

    func update(
        _ state: SessionUiState?,
        readVisibleBounds: () -> CGRect? = { nil }
    ) {
        model.uiState = state

        guard state?.mode == .normal else {
            panel.orderOut(nil)
            return
        }

        guard !panel.isVisible else {
            let frame = NSStringFromRect(panel.frame)
            log.notice(
                "Statusline already visible at \(frame, privacy: .public)"
            )
            return
        }

        guard let bounds = readVisibleBounds() else {
            log.notice("Statusline has no visible field bounds")
            return
        }

        let rect = NSStringFromRect(bounds)
        let size = NSStringFromSize(panel.frame.size)
        log.notice(
            "Statusline placing beside \(rect, privacy: .public), panel size \(size, privacy: .public)"
        )
        positionPanel(beside: bounds)
    }

    private func positionPanel(beside bounds: CGRect) {
        guard
            let screen = NSScreen.screens.first(where: {
                $0.frame.intersects(bounds)
            })
        else { return }

        let visibleFrame = screen.visibleFrame
        let size = panel.frame.size
        let gap: CGFloat = 4

        let below = bounds.minY - gap - size.height
        let above = bounds.maxY + gap
        let preferredY = below >= visibleFrame.minY ? below : above

        let x = max(
            visibleFrame.minX,
            min(bounds.minX, visibleFrame.maxX - size.width)
        )
        let y = max(
            visibleFrame.minY,
            min(preferredY, visibleFrame.maxY - size.height)
        )

        panel.setFrameOrigin(NSPoint(x: x, y: y))
        panel.orderFrontRegardless()
    }
}
