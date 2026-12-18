import Combine
import OSLog
import SwiftUI
import VimUniversalCoreFFI

private let log = Logger(
    subsystem: "com.balatero.VimUniversal",
    category: "controller"
)

private let rowHeight: CGFloat = 24
private let noticeHeight: CGFloat = 28

@MainActor
final class StatuslineModel: ObservableObject {
    @Published var uiState: SessionUiState?
}

extension UserFacingNotice {
    fileprivate var content: (code: String, message: String) {
        let code: UInt32
        let message: String
        switch self {
        case .warning(.unsupportedCommand(let command)):
            code = VU_USER_NOTICE_WARNING_UNSUPPORTED_COMMAND
            message = String(
                localized: "Command “\(command)” isn’t supported yet"
            )
        case .error(.selectionReadbackMismatch):
            code = VU_USER_NOTICE_ERROR_SELECTION_READBACK_MISMATCH
            message = String(localized: "Couldn’t verify the selection")
        case .error(.inputQueueOverflow(let limit)):
            code = VU_USER_NOTICE_ERROR_INPUT_QUEUE_OVERFLOW
            message = String(localized: "Input queue full (limit \(limit))")
        }
        return (style.prefix + String(format: "%04u", code), message)
    }

    fileprivate var style: (prefix: String, text: Color, background: Color) {
        switch self {
        case .warning:
            (
                "W",
                Color(red: 1, green: 0.81, blue: 0.48),
                Color(red: 0.21, green: 0.16, blue: 0.10)
            )
        case .error:
            (
                "E",
                Color(red: 1, green: 0.59, blue: 0.63),
                Color(red: 0.22, green: 0.11, blue: 0.16)
            )
        }
    }
}

private struct StatuslineNoticeRow: View {
    let notice: UserFacingNotice
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var revealed = false

    var body: some View {
        let (code, message) = notice.content
        let style = notice.style
        HStack(spacing: 8) {
            Text(verbatim: code)
                .bold()
                .fixedSize()
            Text(verbatim: message)
                .lineLimit(1)
                .minimumScaleFactor(0.85)
        }
        .foregroundStyle(style.text)
        .padding(.horizontal, 8)
        .frame(maxWidth: .infinity, alignment: .leading)
        .frame(height: noticeHeight)
        .background(style.background)
        .offset(y: revealed || reduceMotion ? 0 : -noticeHeight)
        .clipped()
        .onAppear {
            withAnimation(.easeOut(duration: 0.15)) { revealed = true }
        }
    }
}

private struct StatuslineView: View {
    @ObservedObject var model: StatuslineModel

    var body: some View {
        VStack(spacing: 0) {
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
                    .frame(width: 9, height: rowHeight)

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
                .frame(maxWidth: .infinity, alignment: .leading)
                .frame(height: rowHeight)

                if let notice = state.notice {
                    StatuslineNoticeRow(notice: notice)
                }
            }
        }
        .font(.system(size: 12, design: .monospaced))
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
        case .visual:
            ("VISUAL", Color(red: 206 / 255, green: 158 / 255, blue: 252 / 255))
        }
    }
}

@MainActor
final class FieldStatusline {
    private let model = StatuslineModel()
    private let panel: NSPanel
    private var fieldBounds: CGRect?

    init() {
        panel = NSPanel(
            contentRect: NSRect(x: 0, y: 0, width: 160, height: rowHeight),
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: false
        )

        panel.ignoresMouseEvents = true
        panel.hidesOnDeactivate = false
        panel.level = .floating

        let host = NSHostingView(rootView: StatuslineView(model: model))
        host.sizingOptions = []
        panel.contentView = host
    }

    func update(
        _ state: SessionUiState?,
        readVisibleBounds: () -> CGRect? = { nil }
    ) {
        model.uiState = state

        // A caret mismatch retires the session in Insert with an error.
        let hasNotice = state?.notice != nil
        guard let state, state.mode != .insert || hasNotice else {
            fieldBounds = nil
            panel.orderOut(nil)
            return
        }

        let height = hasNotice ? rowHeight + noticeHeight : rowHeight
        guard !panel.isVisible || panel.frame.height != height else { return }

        // Resize around the same field without another Accessibility query.
        guard let bounds = fieldBounds ?? readVisibleBounds() else {
            log.debug("Statusline has no visible field bounds")
            return
        }

        fieldBounds = bounds
        positionPanel(beside: bounds, height: height)
    }

    private func positionPanel(beside bounds: CGRect, height: CGFloat) {
        guard
            let screen = NSScreen.screens.first(where: {
                $0.frame.intersects(bounds)
            })
        else { return }

        let visibleFrame = screen.visibleFrame

        // Give notices room to stay legible even under a narrow text field.
        let width =
            model.uiState?.notice == nil
            ? bounds.width : max(bounds.width, 310)
        let size = NSSize(width: min(width, visibleFrame.width), height: height)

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
