import Foundation
#if os(iOS)
import UIKit

/// What the phone may look at on the pasteboard without triggering the system
/// "Allow Paste" prompt (`has*` and `changeCount` are prompt-free; the content
/// accessors are not). Injected so tests never touch the real pasteboard.
public protocol PasteboardReading {
    var changeCount: Int { get }
    var hasURLs: Bool { get }
    var hasStrings: Bool { get }
    var hasImages: Bool { get }
    var url: URL? { get }
    var string: String? { get }
    var image: UIImage? { get }
}

extension UIPasteboard: PasteboardReading {}
#endif

public enum ClipboardContentKind: Equatable {
    case link, text, image
}

public struct ClipboardOffer: Equatable {
    public let changeCount: Int
    public let kind: ClipboardContentKind

    public init(changeCount: Int, kind: ClipboardContentKind) {
        self.changeCount = changeCount
        self.kind = kind
    }
}

#if os(iOS)
/// Decides whether the clipboard holds something new worth offering. The
/// pasteboard is never "empty of history", so the stored change count is the
/// only thing that stops the same content being offered on every foreground.
public struct ClipboardOfferGate {
    let pasteboard: PasteboardReading
    let defaults: UserDefaults
    let defaultsKey: String

    public init(
        pasteboard: PasteboardReading,
        defaults: UserDefaults,
        defaultsKey: String = "send.lastOfferedChangeCount"
    ) {
        self.pasteboard = pasteboard
        self.defaults = defaults
        self.defaultsKey = defaultsKey
    }

    public func pendingOffer() -> ClipboardOffer? {
        let count = pasteboard.changeCount
        if defaults.object(forKey: defaultsKey) as? Int == count { return nil }
        if pasteboard.hasURLs { return ClipboardOffer(changeCount: count, kind: .link) }
        if pasteboard.hasStrings { return ClipboardOffer(changeCount: count, kind: .text) }
        if pasteboard.hasImages { return ClipboardOffer(changeCount: count, kind: .image) }
        return nil
    }

    /// Record an offer (or its dismissal) so it is not made again.
    public func markHandled(_ offer: ClipboardOffer) {
        defaults.set(offer.changeCount, forKey: defaultsKey)
    }
}
#endif

/// The buttons shown for an offer: Process always, then one Send per peer.
public enum SendChoice: Hashable, Identifiable {
    case process
    case send(SendPeer)

    public var id: String {
        switch self {
        case .process: return "process"
        case .send(let peer): return "send-\(peer.fingerprint)"
        }
    }

    public static func choices(peers: [SendPeer]) -> [SendChoice] {
        [.process] + peers.sorted { $0.alias.localizedCaseInsensitiveCompare($1.alias) == .orderedAscending }.map(SendChoice.send)
    }
}
