import Foundation

/// Block rules for agent chats and computers: a fixed floor (the built-in terms plus the app's own), plus the
/// owner's list kept in UserDefaults under a key the app supplies. Matching is case-insensitive and unchanged.
public struct AgentBlocklistRules: Sendable {
    /// Blocked in every app, whatever the owner saves.
    public static let builtInFloor = [
        "system settings", "system preferences", "security", "password", "keychain", "administrator", "sudo",
        "authentication", "touch id", "face id",
    ]

    public let hardFloor: [String]
    public let storageKey: String

    public init(appTerms: [String], storageKey: String) {
        hardFloor = appTerms + Self.builtInFloor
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
