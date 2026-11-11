import VimUniversalCoreFFI

public struct Selection {
    public let start: UInt64
    public let length: UInt64

    public init(start: UInt64, length: UInt64) {
        self.start = start
        self.length = length
    }
}

public enum FieldSnapshotError: Error {
    case invalidSnapshot
}

public func validateFieldSnapshot(text: String, selection: Selection) throws
    -> Selection
{
    let units = Array(text.utf16)
    let result = units.withUnsafeBufferPointer { buffer in
        vu_validate_field_snapshot(
            VUFieldSnapshot(
                text: buffer.baseAddress,
                text_len: buffer.count,
                selection: VUSelection(
                    start: selection.start,
                    length: selection.length
                )
            )
        )
    }

    guard result.status == VU_STATUS_OK else {
        throw FieldSnapshotError.invalidSnapshot
    }

    return Selection(
        start: result.selection.start,
        length: result.selection.length
    )
}
