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
                let mode = modeStyle(for: state.mode)
                HStack(spacing: 0) {
                    Text(mode.label)
                        .bold()
                        .foregroundColor(
                            Color(
                                red: 25 / 255,
                                green: 35 / 255,
                                blue: 49 / 255
                            )
                        )
                        .padding(.horizontal, 8)
                        .frame(maxHeight: .infinity)
                        .background(mode.color)

                    Path { path in
                        path.move(to: .zero)
                        path.addLine(to: CGPoint(x: 9, y: 12))
                        path.addLine(to: CGPoint(x: 0, y: 24))
                        path.closeSubpath()
                    }
                    .fill(mode.color)
                    .frame(width: 9, height: 24)

                    Text(verbatim: state.pendingInput)
                        .foregroundColor(
                            Color(
                                red: 200 / 255,
                                green: 212 / 255,
                                blue: 248 / 255
                            )
                        )
                        .padding(.leading, 8)
                }
                .font(.system(size: 12, design: .monospaced))
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .frame(height: 24)
        .background(Color(red: 30 / 255, green: 32 / 255, blue: 49 / 255))
    }

    private func modeStyle(for mode: SessionMode) -> (
        label: String, color: Color
    ) {
        switch mode {
        case .normal:
            ("NORMAL", Color(red: 129 / 255, green: 175 / 255, blue: 250 / 255))
        case .insert:
            ("INSERT", Color(red: 151 / 255, green: 219 / 255, blue: 142 / 255))
        // case .visual: ("VISUAL", Color(red: 206/255, green: 158/255, blue: 252/255))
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

        let size = NSSize(
            // stretch the statusline to the width of the field
            width: min(bounds.width, visibleFrame.width),
            height: panel.frame.height
        )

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

        panel.setFrame(
            NSRect(origin: NSPoint(x: x, y: y), size: size),
            display: true
        )
        panel.orderFrontRegardless()
    }
}
