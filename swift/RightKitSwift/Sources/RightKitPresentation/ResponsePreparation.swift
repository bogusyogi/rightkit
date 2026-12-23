import Foundation

/// The answer a panel is showing, and its composed document once there is one.
public struct ResponseDisplay: Equatable, Sendable {
    public let panelID: String
    public let revision: UInt64
    public var document: ResponseDocument?
    public let provider: String?

    public init(panelID: String, revision: UInt64, document: ResponseDocument?, provider: String?) {
        self.panelID = panelID
        self.revision = revision
        self.document = document
        self.provider = provider
    }
}

/// Composes answer text into documents off the main actor and keeps the last few.
@MainActor
public final class ResponseDocumentCache {
    private struct Key: Hashable {
        let panelID: String
        let revision: UInt64
    }

    private let capacity: Int
    private var cache: [Key: ResponseDocument] = [:]
    private var order: [Key] = []
    private var inflight: [Key: Task<Void, Never>] = [:]

    public init(capacity: Int = 8) {
        self.capacity = capacity
    }

    /// FNV-1a of the answer.
    public nonisolated static func revision(of answer: String) -> UInt64 {
        var hash: UInt64 = 0xcbf2_9ce4_8422_2325
        for byte in answer.utf8 {
            hash ^= UInt64(byte)
            hash = hash &* 0x0000_0100_0000_01b3
        }
        return hash
    }

    public func cached(panelID: String, revision: UInt64) -> ResponseDocument? {
        cache[Key(panelID: panelID, revision: revision)]
    }

    public func prepare(panelID: String, answer: String, revision: UInt64,
                        isCurrent: @escaping @MainActor @Sendable () -> Bool,
                        publish: @escaping @MainActor @Sendable (ResponseDocument) -> Void) {
        let key = Key(panelID: panelID, revision: revision)
        guard inflight[key] == nil else { return }
        let task = Task.detached(priority: .userInitiated) { [weak self] in
            let document = ResponsePlan.compose(
                id: panelID, revision: revision, canonicalText: answer,
                projections: [.text(TextDocument.parse(answer))])
            guard !Task.isCancelled else { return }
            await MainActor.run { [weak self] in
                guard let self else { return }
                self.inflight[key] = nil
                self.store(document, for: key)
                if isCurrent() { publish(document) }
            }
        }
        inflight[key] = task
    }

    public func cancelPending() {
        inflight.values.forEach { $0.cancel() }
        inflight.removeAll()
    }

    private func store(_ document: ResponseDocument, for key: Key) {
        cache[key] = document
        order.removeAll { $0 == key }
        order.append(key)
        while order.count > capacity {
            cache[order.removeFirst()] = nil
        }
    }
}
