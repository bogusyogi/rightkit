import Foundation

/// A computer (or other device) discovered on the local network.
public struct SendPeer: Identifiable, Hashable, Sendable {
    /// SHA-256 of the device certificate, 64 lowercase hex characters.
    public let fingerprint: String
    public let alias: String
    /// desktop, mobile, web, headless, server.
    public let deviceType: String
    public let host: String
    public let port: Int

    public init(fingerprint: String, alias: String, deviceType: String, host: String, port: Int) {
        self.fingerprint = fingerprint
        self.alias = alias
        self.deviceType = deviceType
        self.host = host
        self.port = port
    }

    public var id: String { fingerprint }
}

/// One item that arrived from another device.
public struct ReceivedItem: Identifiable, Hashable, Sendable {
    public enum Kind: Hashable, Sendable {
        case text(String)
        case link(URL)
        case file(url: URL, name: String, size: Int64, mime: String)
        /// An image file. Saved to Photos automatically only when the sender is
        /// certificate-proven and trusted; otherwise it behaves like a file.
        case picture(url: URL, name: String)
    }

    public let id: UUID
    public let senderAlias: String
    public let senderFingerprint: String
    public let kind: Kind
    public let receivedAt: Date
    /// The sender was certificate-proven and trusted when this arrived. Only
    /// such items may be acted on without asking (pictures go to Photos).
    public let fromTrustedProvenSender: Bool

    /// A file or picture from a sender that is not proven and trusted needs one
    /// more tap (a confirmation) before it is saved; trusted senders save directly.
    public var needsSaveConfirmation: Bool { !fromTrustedProvenSender }

    /// The received payload, for a file or a picture.
    public var fileURL: URL? {
        switch kind {
        case .file(let url, _, _, _), .picture(let url, _): return url
        case .text, .link: return nil
        }
    }

    public init(
        id: UUID, senderAlias: String, senderFingerprint: String, kind: Kind,
        receivedAt: Date, fromTrustedProvenSender: Bool
    ) {
        self.id = id
        self.senderAlias = senderAlias
        self.senderFingerprint = senderFingerprint
        self.kind = kind
        self.receivedAt = receivedAt
        self.fromTrustedProvenSender = fromTrustedProvenSender
    }
}

/// A transfer that needs the user's decision. Carries no sender content on
/// purpose: nothing a sender wrote (text, link, file name) may be shown before
/// Accept. A sender that is both certificate-proven and on the trusted list is
/// accepted by the engine without asking and never appears here; a matching
/// name or fingerprint alone is not proof.
public struct IncomingOffer: Identifiable, Hashable, Sendable {
    public let id: UUID
    public let senderAlias: String
    public let senderFingerprint: String
    /// The sender presented its certificate in the TLS handshake.
    public let certificateProven: Bool
    /// The sender is on this phone's trusted list.
    public let trusted: Bool

    public init(id: UUID, senderAlias: String, senderFingerprint: String, certificateProven: Bool, trusted: Bool) {
        self.id = id
        self.senderAlias = senderAlias
        self.senderFingerprint = senderFingerprint
        self.certificateProven = certificateProven
        self.trusted = trusted
    }

    public var autoAccepted: Bool { certificateProven && trusted }
}

public enum SendResult: Equatable, Sendable {
    case sent
    case failed(String)
}

@MainActor
public protocol SendEngine: AnyObject {
    /// Emits the current peer list immediately on subscription, then again on
    /// every change.
    func peerUpdates() -> AsyncStream<[SendPeer]>
    /// Items received from other devices while the engine is running: those
    /// auto-accepted from proven, trusted senders, and those the user accepted.
    /// Contract the app relies on and cannot check itself: nothing from an
    /// unaccepted offer is ever emitted, and `fromTrustedProvenSender` is true
    /// only when the sender proved its certificate in the handshake AND is on
    /// the trusted list. A real engine must carry both as named parity tests.
    func receivedItems() -> AsyncStream<ReceivedItem>
    /// Offers waiting for Accept / Decline. Never contains an auto-accepted one.
    func incomingOffers() -> AsyncStream<IncomingOffer>
    /// Accept: the engine then delivers the content through `receivedItems()`.
    func accept(_ offer: IncomingOffer) async
    func decline(_ offer: IncomingOffer) async

    /// Begin discovery and make this device visible to others.
    func start() async
    func stop() async
    /// App went to the background: iOS gives no background listener.
    func suspend() async
    func resume() async

    /// `clipboard: true` marks a paste, which the receiving computer puts on
    /// its clipboard. `progress` reports 0...1.
    func sendText(
        to peer: SendPeer,
        text: String,
        clipboard: Bool,
        progress: @MainActor @escaping (Double) -> Void
    ) async -> SendResult

    func sendFiles(
        to peer: SendPeer,
        urls: [URL],
        clipboard: Bool,
        progress: @MainActor @escaping (Double) -> Void
    ) async -> SendResult
}

/// The engine a build uses while it has no real transport: no peers,
/// no received items, no offers; sends fail with a plain message. It never
/// touches a network, so the UI shows no "Send to" control and an empty Receive tab.
@MainActor
public final class InertSendEngine: SendEngine {
    private let unavailableMessage: String
    public init(unavailableMessage: String) { self.unavailableMessage = unavailableMessage }

    public func peerUpdates() -> AsyncStream<[SendPeer]> {
        AsyncStream { continuation in continuation.yield([]) }
    }
    public func receivedItems() -> AsyncStream<ReceivedItem> { AsyncStream { _ in } }
    public func incomingOffers() -> AsyncStream<IncomingOffer> { AsyncStream { _ in } }
    public func accept(_ offer: IncomingOffer) async {}
    public func decline(_ offer: IncomingOffer) async {}
    public func start() async {}
    public func stop() async {}
    public func suspend() async {}
    public func resume() async {}

    public func sendText(
        to peer: SendPeer, text: String, clipboard: Bool,
        progress: @MainActor @escaping (Double) -> Void
    ) async -> SendResult {
        .failed(unavailableMessage)
    }

    public func sendFiles(
        to peer: SendPeer, urls: [URL], clipboard: Bool,
        progress: @MainActor @escaping (Double) -> Void
    ) async -> SendResult {
        .failed(unavailableMessage)
    }
}
