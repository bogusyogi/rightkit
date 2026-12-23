import Foundation

/// Block rules for agent chats and computers: a fixed floor the app supplies, plus the owner's own list
/// kept in UserDefaults under a key the app supplies. Matching is case-insensitive and unchanged.
public struct AgentBlocklistRules: Sendable {
    public let hardFloor: [String]
    public let storageKey: String

    public init(hardFloor: [String], storageKey: String) {
        self.hardFloor = hardFloor
        self.storageKey = storageKey
    }

    public var owner: [String] {
        get { (UserDefaults.standard.stringArray(forKey: storageKey) ?? []).map(normal).filter { !$0.isEmpty } }
        nonmutating set { UserDefaults.standard.set(newValue.map(normal).filter { !$0.isEmpty }, forKey: storageKey) }
    }

    private func normal(_ s: String) -> String { s.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() }

    public func blocksChat(title: String) -> Bool {
        let t = title.lowercased()
        return (hardFloor + owner).contains { t.contains($0) }
    }

    public func blocksComputer(id: String, name: String) -> Bool {
        let own = owner
        return own.contains(normal(id)) || own.contains(normal(name))
    }
}
