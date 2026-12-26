#if !os(watchOS)
import Foundation
import RightKitAgentClient

extension AgentSessionStore where Message == TranscriptMessage {
    /// One collection's chats whose title or any message contains `query`, favorites first, then newest.
    public func library(matching query: String, archived: Bool) -> [Record] {
        sessions.filter {
            $0.archived == archived && (query.isEmpty || $0.title.localizedCaseInsensitiveContains(query)
                || $0.messages.contains { $0.text.localizedCaseInsensitiveContains(query) })
        }.sorted { $0.favorite != $1.favorite ? $0.favorite : $0.updatedAt > $1.updatedAt }
    }
}

extension AgentSessionStore {
    /// The newest chats by last update, at most `limit`.
    public func recent(limit: Int) -> [Record] {
        Array(sessions.sorted { $0.updatedAt > $1.updatedAt }.prefix(limit))
    }

    /// The chats these ids name, in their order; an id that names none is left out.
    public func records(ids: [String]) -> [Record] { ids.compactMap { record(id: $0) } }

    public var favoriteSessions: [Record] { activeSessions.filter(\.favorite) }

    /// The first `limit` active chats that are not favorites.
    public func unfavoritedSessions(limit: Int) -> [Record] {
        Array(activeSessions.filter { !$0.favorite }.prefix(limit))
    }

    /// Every conversation sharing the origin of `id`, oldest first; empty when `id` names none.
    public func lineage(of id: String?) -> [Record] {
        guard let id, let current = record(id: id) else { return [] }
        let origin = lineageOrigin(of: current)
        return sessions.filter { lineageOrigin(of: $0) == origin }.sorted { $0.createdAt < $1.createdAt }
    }

    /// The furthest ancestor still known; the visited set stops a parent cycle.
    private func lineageOrigin(of record: Record) -> String {
        var current = record
        var visited = Set<String>()
        while let parent = current.parentSessionId, visited.insert(current.id).inserted,
              let ancestor = self.record(id: parent) {
            current = ancestor
        }
        return current.parentSessionId ?? current.id
    }
}

/// Removal that waits for a confirmation and keeps the last removed item for one undo.
public struct ConfirmedRemoval<Item> {
    /// The item waiting to be confirmed.
    public var pending: Item?
    public private(set) var removed: Item?

    public init() {}

    /// The confirmed item, once.
    public mutating func confirm() -> Item? {
        defer { pending = nil }
        return pending
    }

    public mutating func didRemove(_ item: Item) {
        removed = item
    }

    public mutating func undo(_ restore: (Item) -> Void) {
        guard let item = removed else { return }
        restore(item)
        removed = nil
    }
}

extension AgentSessionRecord where Message == TranscriptMessage {
    /// The line under a recent chat: `working` while its turn runs, else the start of its last message.
    public func recentPreview(
        currentSessionID: String?, isTurnActive: Bool, working: String, empty: String, limit: Int = 85
    ) -> String {
        if id == currentSessionID && isTurnActive { return working }
        return String(lastLine(empty: empty).prefix(limit))
    }

    /// The last message's text, or `empty` for a chat with none.
    public func lastLine(empty: String) -> String { messages.last?.text ?? empty }
}
#endif
