import Combine
import Foundation

/// A scratchpad, not a history: an item leaves as soon as it is used or
/// dismissed, nothing is kept across launches, nothing is synced. In memory
/// only; file payloads live in `receivedDirectory`, which is emptied on launch
/// and per item on removal.
@MainActor
public final class ReceiveStore: ObservableObject {
    /// Where engines place received file payloads.
    public nonisolated static var receivedDirectory: URL {
        FileManager.default.temporaryDirectory.appendingPathComponent("ReceivedItems", isDirectory: true)
    }

    @Published public private(set) var items: [ReceivedItem] = []
    @Published public private(set) var offers: [IncomingOffer] = []
    /// Dismissable "Saved to Photos" confirmations. Not a history.
    @Published public private(set) var notices: [SavedNotice] = []

    public struct SavedNotice: Identifiable, Equatable {
        public let id = UUID()
        public enum Place { case photos, files }
        public let place: Place
        public let name: String
        public let senderAlias: String
        /// Plain explanation when a chosen folder was not used.
        public var message: String? = nil

        public init(place: Place, name: String, senderAlias: String, message: String? = nil) {
            self.place = place
            self.name = name
            self.senderAlias = senderAlias
            self.message = message
        }
    }

    public init() {
        try? FileManager.default.removeItem(at: Self.receivedDirectory)
    }

    public func add(_ item: ReceivedItem) {
        items.append(item)
        items.sort { $0.receivedAt > $1.receivedAt }
    }

    public func addOffer(_ offer: IncomingOffer) {
        guard !offers.contains(where: { $0.id == offer.id }) else { return }
        offers.append(offer)
    }

    public func removeOffer(_ id: UUID) {
        offers.removeAll { $0.id == id }
    }

    public func addNotice(_ notice: SavedNotice) { notices.append(notice) }
    public func removeNotice(_ id: UUID) { notices.removeAll { $0.id == id } }

    /// Used or dismissed: drop the item and its temp file.
    public func remove(_ id: UUID) {
        guard let item = items.first(where: { $0.id == id }) else { return }
        switch item.kind {
        case .file(let url, _, _, _), .picture(let url, _): try? FileManager.default.removeItem(at: url)
        case .text, .link: break
        }
        items.removeAll { $0.id == id }
    }
}
