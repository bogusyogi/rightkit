import Foundation

/// Updates a collapsed surface keeps back until it opens: what a closed view would draw the same is not
/// worth a redraw.
public struct RightKitHeldUpdates<Content: Equatable, Key: Hashable, Entry: Equatable> {
    private var content: Content?
    private var entries: [Key: Entry] = [:]

    public init() {}

    /// Takes in new content. Answers what to show now; nil when nothing changed, or when it is held
    /// because the surface is collapsed and `looksSame` as it stands.
    public mutating func offer(_ next: Content, current: Content, isCollapsed: Bool,
                               looksSame: () -> Bool) -> Content? {
        guard next != current else {
            content = nil
            return nil
        }
        if isCollapsed, looksSame() {
            content = next
            return nil
        }
        content = nil
        return next
    }

    /// Takes in one keyed entry. Answers it to show now; nil when it is unchanged, ignored, or held
    /// because the surface is collapsed.
    public mutating func offer(_ next: Entry, for key: Key, current: Entry, isCollapsed: Bool,
                               isIgnored: Bool = false) -> Entry? {
        if isIgnored { return nil }
        if current == next {
            entries.removeValue(forKey: key)
            return nil
        }
        if isCollapsed {
            entries[key] = next
            return nil
        }
        entries.removeValue(forKey: key)
        return next
    }

    /// The held content, handed over once.
    public mutating func takeContent() -> Content? {
        defer { content = nil }
        return content
    }

    /// The held entries, handed over once.
    public mutating func takeEntries() -> [Key: Entry] {
        defer { entries = [:] }
        return entries
    }

    /// Whether the clock a view shows has to move: at once while it is in view, else once it is `every`
    /// seconds behind.
    public static func clockIsDue(shown: Date, now: Date, isInView: Bool, every: TimeInterval = 30) -> Bool {
        isInView || now.timeIntervalSince(shown) >= every
    }
}
