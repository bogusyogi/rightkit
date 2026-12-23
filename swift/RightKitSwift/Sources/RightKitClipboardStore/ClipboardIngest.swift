#if os(macOS)
import Foundation

/// Drops a capture that repeats the last admitted one within 0.3 seconds. A forced screenshot is never dropped.
public struct ClipDuplicateGate: Sendable {
    private var lastDigest = ""
    private var lastAt = 0.0

    public init() {}

    /// False when `prepared` is such a repeat; otherwise records it as the last admitted capture and returns true.
    public mutating func admit(_ prepared: ClipPrepared) -> Bool {
        if !prepared.forceScreenshot, prepared.digest == lastDigest, prepared.at - lastAt < 0.3 { return false }
        lastDigest = prepared.digest
        lastAt = prepared.at
        return true
    }
}

/// How a capture becomes a history item: a repeat refreshes the stored item, and a new one gets its lane and stack.
public enum ClipIngest {
    /// Refreshes the stored item at `index` for a repeated capture, moves it to the front and returns it.
    /// A forced screenshot promotes an unprotected, unlocked main-lane image into the screenshot lane.
    @discardableResult
    public static func refresh(_ items: inout [ClipItem], at index: Int, with prepared: ClipPrepared) -> ClipItem {
        var item = items.remove(at: index)
        item.lastUsedAt = prepared.at
        if let source = prepared.source { item.sourceApp = source }
        if prepared.forceScreenshot, item.kind == .image, item.lane == .main, !item.isProtected,
           item.meta.laneLocked != true {
            item.lane = .screenshot
            item.meta.screenshot = true
            item.meta.stackId = ClipHistory.stackID(in: &items, at: item.createdAt, excluding: item.id)
        }
        items.insert(item, at: 0)
        return item
    }

    /// The new history item for a capture. An image that `ClipCaptureRules.isScreenshot` calls a screenshot
    /// joins a stack of recent screenshots in `items`.
    @MainActor
    public static func newItem(_ prepared: ClipPrepared, id: String, items: inout [ClipItem], appID: String) -> ClipItem {
        var meta = prepared.meta
        var lane = ClipLane.main
        if prepared.kind == .image {
            if ClipCaptureRules.isScreenshot(prepared, appID: appID) {
                lane = .screenshot
                meta.screenshot = true
                meta.stackId = ClipHistory.stackID(in: &items, at: prepared.at, excluding: id)
            } else {
                meta.screenshot = false
            }
        }
        return ClipItem(
            id: id, kind: prepared.kind, preview: prepared.preview, title: nil,
            sourceApp: prepared.source, createdAt: prepared.at, lastUsedAt: prepared.at,
            useCount: 0, pinned: false, boards: [], size: prepared.size, digest: prepared.digest,
            lane: lane, meta: meta, concealed: false)
    }
}
#endif
