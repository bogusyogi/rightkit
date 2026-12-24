import Foundation

/// What the card of a sharing gauge holds at one moment: the transfer under way, else where sharing
/// stands, and which of its rows are shown.
public struct RightKitShareCell: Equatable, Sendable {
    public enum Status: Equatable, Sendable {
        case off
        case starting
        case error(String)
        case releaseToSend(String)
        case idle
    }

    /// The row that reports a message that did not arrive; it stays while the card is quiet.
    public static let failedMessageRowID = "agents-last"

    /// The newest transfer that is active or waiting.
    public let transfer: RightKitShareTransfer?
    /// Where sharing stands, shown when no transfer is under way.
    public let status: Status
    /// Sharing is up with nothing to report, so the status, the chat activity and the chat rows are left out.
    public let isQuiet: Bool
    public let showsNetworkHint: Bool
    /// Whether the received shelf and the devices to paste to can be shown.
    public let showsLists: Bool

    /// `dropTarget` names the device a file dragged over the gauge would go to.
    public init(live: RightKitShareState?, enabled: Bool, dropTarget: String?) {
        transfer = live?.transfers.last(where: \.isOpen)
        if !enabled {
            status = .off
        } else if let live {
            if let error = live.error {
                status = .error(error)
            } else if let dropTarget {
                status = .releaseToSend(dropTarget)
            } else {
                status = .idle
            }
        } else {
            status = .starting
        }
        isQuiet = transfer == nil && enabled && live != nil && live?.error == nil && dropTarget == nil
        showsNetworkHint = live?.localNetwork == "blocked"
        showsLists = enabled && live != nil
    }

    public func keeps(row id: String) -> Bool { !isQuiet || id == Self.failedMessageRowID }
}

extension RightKitShareTransfer {
    public var isSending: Bool { direction == "send" }
    /// Offered and not yet accepted.
    public var isWaiting: Bool { state == "waiting" }
}

/// The text a card row carries for the received tiles and the device boxes, and what is read back
/// from it to size the row.
public enum RightKitShareRowText {
    public static func tiles(_ ids: [String]) -> String { ids.joined(separator: "|") }

    public static func tileCount(_ text: String) -> Int {
        text.split(separator: "|", omittingEmptySubsequences: true).count
    }

    public static func boxCount(_ text: String) -> Int { max(tileCount(text) - 1, 0) }
}

#if os(macOS)
extension RightKitShareRowText {
    /// `tag` is the host's word for a box's route.
    public static func boxes(_ boxes: [RightKitShareBox], clipboardHasContent: Bool,
                             tag: (RightKitShareBox) -> String) -> String {
        (clipboardHasContent ? "clip" : "noclip") + "|"
            + boxes.map { "\($0.id):\(tag($0)):\($0.isDefault):\($0.queues)" }.joined(separator: "|")
    }
}
#endif
