import ApplicationServices
import OSLog

private let log = Logger(
    subsystem: "com.balatero.VimUniversal",
    category: "field-adapter"
)

public protocol FieldAdapter {
    /// Compare the underlying targets across repeated focus observations.
    func representsSameField(as other: any FieldAdapter) -> Bool

    /// Locate the visible part of the field in screen points.
    func readVisibleBounds() -> CGRect?

    /// Read the capabilities and input state Rust uses to decide eligibility.
    func readInputFacts() -> FieldInputFacts?

    /// Read the text and its UTF-16 selection together.
    func readSnapshot() -> FieldSnapshotOutcome

    /// Move the caret and report the observed selection.
    func setCaret(atUTF16Offset offset: UInt64) -> CaretChangeOutcome

    /// Set a selection range from start, with given length
    func setSelection(
        atUTF16Start utf16Start: UInt64,
        withUTF16Length utf16Length: UInt64
    ) -> CaretChangeOutcome

    /// Return the process ID associated with this
    func readProcessID() -> pid_t?
}

public final class AXFieldAdapter: FieldAdapter {
    private var element: AXUIElement

    public init(_ field: AXUIElement) {
        element = field
    }

    public static func fromAXUIElement(_ element: AXUIElement?)
        -> AXFieldAdapter?
    {
        guard let element else { return nil }

        return isTextFieldOrArea(element) ? AXFieldAdapter(element) : nil
    }

    public func readProcessID() -> pid_t? {
        var pid: pid_t = 0
        let status = AXUIElementGetPid(element, &pid)
        guard status == .success, pid > 0 else {
            log.error("AXUIElementGetPid failed status=\(status.rawValue)")
            return nil
        }

        return pid
    }

    /// Returns a CGRect in AppKit screen coordinates, measured in points.
    /// Y increases as it goes upwards; y = 0 is considered the bottom of
    /// the primary screen.
    ///
    /// The bounds are clipped to the enclosing scroll areas and/or the window.
    ///
    /// Returns `nil` if bounds are unavailable or empty.
    public func readVisibleBounds() -> CGRect? {
        // Grab the bounds of the current element:
        guard var bounds = readAXFrame(of: element), !bounds.isEmpty else {
            return nil
        }

        var current = element
        while true {
            // Get the current's parent
            var parentValue: CFTypeRef?
            guard
                AXUIElementCopyAttributeValue(
                    current,
                    kAXParentAttribute as CFString,
                    &parentValue
                )
                    == .success, let parentValue,
                CFGetTypeID(parentValue) == AXUIElementGetTypeID()
            else { return nil }

            let parent = parentValue as! AXUIElement

            // Get the parent's role
            var roleValue: CFTypeRef?
            guard
                AXUIElementCopyAttributeValue(
                    parent,
                    kAXRoleAttribute as CFString,
                    &roleValue
                )
                    == .success, let role = roleValue as? String
            else { return nil }

            // A text area may span 100 lines while its scroll area shows only
            // five.
            //
            // Clip to each enclosing scroll area and finally to the window.
            if role == kAXScrollAreaRole || role == kAXWindowRole {
                guard let frame = readAXFrame(of: parent) else { return nil }
                bounds = bounds.intersection(frame)
                guard !bounds.isEmpty else { return nil }

                if role == kAXScrollAreaRole, CFEqual(current, element),
                    Self.role(of: element) == kAXTextAreaRole
                {
                    bounds.origin.x = frame.minX
                    bounds.size.width = frame.width
                }
            }

            // Stop traversing up parents once we hit the window
            if role == kAXWindowRole { break }

            current = parent
        }

        // AX measures Y downwards from the top of the primary display.
        // AppKit measures Y upwards from the bottom of that same display.
        let screenTop = CGDisplayBounds(CGMainDisplayID()).height
        return CGRect(
            x: bounds.minX,
            y: screenTop - bounds.maxY,
            width: bounds.width,
            height: bounds.height
        )
    }

    public func setCaret(atUTF16Offset offset: UInt64) -> CaretChangeOutcome {
        return setSelection(atUTF16Start: offset, withUTF16Length: 0)
    }

    public func setSelection(
        atUTF16Start utf16Start: UInt64,
        withUTF16Length utf16Length: UInt64
    ) -> CaretChangeOutcome {
        guard let location = Int(exactly: utf16Start),
            let length = Int(exactly: utf16Length)
        else { return .refusedBeforeChange }

        var range = CFRange(location: location, length: length)

        guard let value = AXValueCreate(.cfRange, &range) else {
            return .refusedBeforeChange
        }

        let status = AXUIElementSetAttributeValue(
            element,
            kAXSelectedTextRangeAttribute as CFString,
            value
        )
        guard status == .success else {
            return .unresolved
        }

        return .finished(readback: readSnapshot())
    }

    public func readSnapshot() -> FieldSnapshotOutcome {
        // Ensure we aren't trying to read from a secure field
        var subroleValue: CFTypeRef?
        let subroleStatus = AXUIElementCopyAttributeValue(
            element,
            kAXSubroleAttribute as CFString,
            &subroleValue
        )

        switch subroleStatus {
        case .success:
            guard let subrole = subroleValue as? String,
                subrole != kAXSecureTextFieldSubrole
            else {
                return .acquisitionFailed
            }
        case .attributeUnsupported, .noValue:
            break
        case .invalidUIElement:
            return .targetUnavailable
        default:
            return .acquisitionFailed
        }

        // Read the text contents
        var textValue: CFTypeRef?
        let textStatus = AXUIElementCopyAttributeValue(
            element,
            kAXValueAttribute as CFString,
            &textValue
        )

        if textStatus == .invalidUIElement { return .targetUnavailable }
        guard textStatus == .success, let text = textValue as? String else {
            return .acquisitionFailed
        }

        // Read the selection (position, length) range
        var selectionValue: CFTypeRef?
        let selectionValueStatus = AXUIElementCopyAttributeValue(
            element,
            kAXSelectedTextRangeAttribute as CFString,
            &selectionValue
        )

        if selectionValueStatus == .invalidUIElement {
            return .targetUnavailable
        }
        guard
            selectionValueStatus == .success,
            let selectionValue,
            CFGetTypeID(selectionValue) == AXValueGetTypeID()
        else {
            return .acquisitionFailed
        }

        let axValue = selectionValue as! AXValue
        var range = CFRange()

        guard AXValueGetValue(axValue, .cfRange, &range) else {
            return .acquisitionFailed
        }

        return .available(
            text: text,
            selection: NSRange(location: range.location, length: range.length),
        )
    }

    public func representsSameField(as other: any FieldAdapter) -> Bool {
        guard let other = other as? AXFieldAdapter else { return false }

        return CFEqual(element, other.element)
    }

    public func readInputFacts() -> FieldInputFacts? {
        // isPassword
        var subroleValue: CFTypeRef?
        let subroleStatus = AXUIElementCopyAttributeValue(
            element,
            kAXSubroleAttribute as CFString,
            &subroleValue
        )

        let isPassword: Bool
        switch subroleStatus {
        case .success:
            guard let subrole = subroleValue as? String else {
                log.error("Field facts unavailable, invalid AXSubrole")
                return nil
            }
            isPassword = subrole == kAXSecureTextFieldSubrole
        case .noValue, .attributeUnsupported:
            isPassword = false
        default:
            log.error("AXSubrole read failed status=\(subroleStatus.rawValue)")
            return nil
        }

        if isPassword {
            return FieldInputFacts(
                canReadTextAndSelection: false,
                canSetSelection: false,
                isPassword: true,
                composition: .unknown
            )
        }

        var names: CFArray?
        let namesStatus = AXUIElementCopyAttributeNames(element, &names)
        guard namesStatus == .success, let attributes = names as? [String]
        else {
            log.error(
                "AX attribute list unavailable status=\(namesStatus.rawValue)"
            )
            return nil
        }

        let hasSelection = attributes.contains(kAXSelectedTextRangeAttribute)
        let canReadTextAndSelection =
            hasSelection && attributes.contains(kAXValueAttribute)

        var settable = DarwinBoolean(false)
        if hasSelection {
            let status = AXUIElementIsAttributeSettable(
                element,
                kAXSelectedTextRangeAttribute as CFString,
                &settable
            )
            switch status {
            case .success: break
            case .attributeUnsupported, .noValue: settable = false
            default:
                log.error(
                    "AXSelectedTextRange settable check failed status=\(status.rawValue)"
                )
                return nil
            }
        }

        return FieldInputFacts(
            canReadTextAndSelection: canReadTextAndSelection,
            canSetSelection: settable.boolValue,
            isPassword: false,
            composition: readComposition()
        )
    }

    private static func role(of element: AXUIElement) -> String? {
        var value: CFTypeRef?
        let status = AXUIElementCopyAttributeValue(
            element,
            kAXRoleAttribute as CFString,
            &value
        )
        guard status == .success, let role = value as? String else {
            log.error("AXRole unavailable status=\(status.rawValue)")
            return nil
        }

        return role
    }

    private static func isTextFieldOrArea(_ element: AXUIElement) -> Bool {
        guard let role = role(of: element) else { return false }
        let accepted = role == kAXTextFieldRole || role == kAXTextAreaRole
        if !accepted {
            log.debug("Rejected focused AXRole=\(role, privacy: .public)")
        }
        return accepted
    }

    private func readComposition() -> CompositionState {
        let attribute = "AXTextInputMarkedRange" as CFString
        var value: CFTypeRef?
        guard
            AXUIElementCopyAttributeValue(element, attribute, &value)
                == .success,
            let value, CFGetTypeID(value) == AXValueGetTypeID()
        else { return .unknown }

        let marked = value as! AXValue
        var range = CFRange()
        guard AXValueGetType(marked) == .cfRange,
            AXValueGetValue(marked, .cfRange, &range),
            range.location >= 0, range.length >= 0
        else { return .unknown }

        if range.length == 0 { return .inactive }
        return range.location == Int.max ? .unknown : .active
    }

    private func readAXFrame(of element: AXUIElement) -> CGRect? {
        var positionValue: CFTypeRef?
        guard
            AXUIElementCopyAttributeValue(
                element,
                kAXPositionAttribute as CFString,
                &positionValue
            )
                == .success,
            let positionValue, CFGetTypeID(positionValue) == AXValueGetTypeID()
        else { return nil }

        var sizeValue: CFTypeRef?
        guard
            AXUIElementCopyAttributeValue(
                element,
                kAXSizeAttribute as CFString,
                &sizeValue
            ) == .success,
            let sizeValue, CFGetTypeID(sizeValue) == AXValueGetTypeID()
        else { return nil }

        var origin = CGPoint.zero
        var size = CGSize.zero

        guard AXValueGetValue(positionValue as! AXValue, .cgPoint, &origin),
            AXValueGetValue(sizeValue as! AXValue, .cgSize, &size)
        else { return nil }

        return CGRect(origin: origin, size: size)
    }
}
