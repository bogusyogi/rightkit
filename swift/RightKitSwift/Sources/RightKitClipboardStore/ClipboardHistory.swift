#if os(macOS)
import Foundation

/// Hands one value at a time from a background queue to the main actor. The newest set replaces any unread one.
public final class ClipPending<Value: Sendable>: @unchecked Sendable {
    private let lock = NSLock()
    private var value: Value?

    public init() {}

    public func set(_ next: Value) {
        lock.lock(); defer { lock.unlock() }
        value = next
    }

    public func take() -> Value? {
        lock.lock(); defer { lock.unlock() }
        let found = value
        value = nil
        return found
    }
}

/// What a removal changes: the removed items, the rest, the boards without them, and where each sat on its boards.
public struct ClipRemoval: Sendable {
    public let removed: [ClipItem]
    public let remaining: [ClipItem]
    public let boards: [ClipBoard]
    public let positions: [String: [String: Int]]

    public init(removed: [ClipItem], remaining: [ClipItem], boards: [ClipBoard], positions: [String: [String: Int]]) {
        self.removed = removed
        self.remaining = remaining
        self.boards = boards
        self.positions = positions
    }
}

/// Pure transforms over the clipboard history arrays. The store owns persistence, timers and thumbnails.
public enum ClipHistory {
    /// Stack id for a new screenshot taken at `time`: joins the newest screenshot within 60 seconds, or starts a new one.
    public static func stackID(in items: inout [ClipItem], at time: Double, excluding id: String) -> String {
        var latest: Int?
        for (index, item) in items.enumerated()
        where item.kind == .image && item.lane == .screenshot && item.id != id {
            if latest == nil || item.createdAt > items[latest ?? 0].createdAt { latest = index }
        }
        if let latest, time - items[latest].createdAt <= 60 {
            if let existing = items[latest].meta.stackId { return existing }
            let fresh = UUID().uuidString.lowercased()
            items[latest].meta.stackId = fresh
            return fresh
        }
        return UUID().uuidString.lowercased()
    }

    public static func markedUsed(_ items: [ClipItem], id: String, now: Double) -> [ClipItem]? {
        guard let index = items.firstIndex(where: { $0.id == id }) else { return nil }
        var next = items
        var item = next.remove(at: index)
        item.lastUsedAt = now
        item.useCount += 1
        next.insert(item, at: 0)
        return next
    }

    public static func pinned(_ items: [ClipItem], id: String, _ pinned: Bool) -> [ClipItem]? {
        guard let index = items.firstIndex(where: { $0.id == id }), items[index].pinned != pinned else { return nil }
        var next = items
        next[index].pinned = pinned
        return next
    }

    public static func laned(_ items: [ClipItem], id: String, screenshot: Bool) -> [ClipItem]? {
        guard let index = items.firstIndex(where: { $0.id == id }), items[index].kind == .image else { return nil }
        var next = items
        next[index].lane = screenshot ? .screenshot : .main
        next[index].meta.screenshot = screenshot
        next[index].meta.laneLocked = true
        return next
    }

    /// Plans removing `ids`. Returns nil when none of them is held.
    public static func removal(ids: [String], items: [ClipItem], boards: [ClipBoard]) -> ClipRemoval? {
        let chosen = Set(ids)
        let removed = items.filter { chosen.contains($0.id) }
        guard !removed.isEmpty else { return nil }
        var positions: [String: [String: Int]] = [:]
        var nextBoards = boards
        for board in nextBoards.indices {
            for item in removed {
                if let place = nextBoards[board].itemOrder.firstIndex(of: item.id) {
                    positions[item.id, default: [:]][nextBoards[board].id] = place
                }
            }
            nextBoards[board].itemOrder.removeAll { chosen.contains($0) }
        }
        return ClipRemoval(
            removed: removed, remaining: items.filter { !chosen.contains($0.id) },
            boards: nextBoards, positions: positions)
    }

    /// Puts an undone removal back where it was: items not already present, on the boards that still exist.
    public static func restoring(_ undo: ClipUndo, items: [ClipItem], boards: [ClipBoard])
        -> (items: [ClipItem], boards: [ClipBoard]) {
        var nextBoards = boards
        var restored: [ClipItem] = []
        for var item in undo.items where !items.contains(where: { $0.id == item.id }) {
            item.boards = item.boards.filter { id in nextBoards.contains { $0.id == id } }
            for board in nextBoards.indices where item.boards.contains(nextBoards[board].id) {
                let place = undo.boardPositions[item.id]?[nextBoards[board].id] ?? 0
                nextBoards[board].itemOrder.insert(item.id, at: min(place, nextBoards[board].itemOrder.count))
            }
            restored.append(item)
        }
        return ((items + restored).sorted { $0.lastUsedAt > $1.lastUsedAt }, nextBoards)
    }

    /// Windows used by "clear the last hour" and "clear older than a day". Nil for `.all`.
    public static func clearWindow(_ scope: ClipClearScope, now: Double) -> (since: Double, newer: Bool)? {
        switch scope {
        case .all: return nil
        case .lastHour: return (now - 3600, true)
        case .olderThanDay: return (now - 86_400, false)
        }
    }

    /// Ids of the unprotected items created at or after `since` (when `newer`) or before it.
    public static func windowIDs(_ items: [ClipItem], since: Double, newer: Bool) -> [String] {
        items
            .filter { !$0.isProtected && (newer ? $0.createdAt >= since : $0.createdAt < since) }
            .map { $0.id }
    }

    /// Bytes held by protected items, or nil while they stay under the cap of `maxMB`.
    public static func protectedOverCap(items: [ClipItem], thumbSizes: [String: Int], maxMB: Int) -> Int? {
        let cap = max(1, maxMB) * 1024 * 1024
        let used = items.filter { $0.isProtected }.reduce(0) { $0 + $1.size + (thumbSizes[$1.id] ?? 0) }
        return used > cap ? used : nil
    }
}
#endif
