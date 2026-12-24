import Foundation

extension AgentInboxItem {
    /// Whether the owner may still take `action` on this finding.
    public func offers(_ action: Action) -> Bool { isLive && !action.done }
}

extension Sequence where Element == AgentInboxItem {
    public var anyUrgent: Bool { contains { $0.urgent } }

    /// `focusedID`, once the item it names is listed.
    public func listed(_ focusedID: String?) -> String? {
        guard let focusedID, contains(where: { $0.id == focusedID }) else { return nil }
        return focusedID
    }
}
