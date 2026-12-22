#if os(iOS)
import UIKit
import UniformTypeIdentifiers

public struct PasteboardWriteReceipt: Sendable {
    public let changeCountBefore: Int
    public let changeCountAfter: Int
    public let hasStrings: Bool
    public let readbackMatches: Bool

    public var traceFields: [String: Any] {
        [
            "pb_change_before": changeCountBefore,
            "pb_change_after": changeCountAfter,
            "pb_has_strings": hasStrings,
            "pb_readback_match": readbackMatches,
        ]
    }
}

extension UIPasteboard {
    /// Writes text that stays on this device (no Universal Clipboard) and reads it back.
    @MainActor
    @discardableResult
    public func setPrivateText(_ text: String) -> PasteboardWriteReceipt {
        let before = changeCount
        setItems(
            [[UTType.utf8PlainText.identifier: text]],
            options: [.localOnly: true]
        )
        return PasteboardWriteReceipt(
            changeCountBefore: before,
            changeCountAfter: changeCount,
            hasStrings: hasStrings,
            readbackMatches: string == text
        )
    }
}
#endif
