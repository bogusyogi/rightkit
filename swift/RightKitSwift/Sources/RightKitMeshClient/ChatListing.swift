import Foundation

/// Which chats a computer's list shows: ranked, searched, filtered and grouped.
public struct ChatListing {
    public static let recentWindow: TimeInterval = 24 * 60 * 60

    private let chats: [ChatSummary]
    private let query: String
    private let showAll: Bool
    private let filter: String?
    private let filtering: Bool
    private let harnessLabel: (Harness) -> String

    /// `filtering` is whether the owner has filter chips on; `filter` is the chosen group.
    public init(
        chats: [ChatSummary], query: String, showAll: Bool, filter: String?, filtering: Bool,
        harnessLabel: @escaping (Harness) -> String
    ) {
        self.chats = chats
        self.query = query
        self.showAll = showAll
        self.filter = filter
        self.filtering = filtering
        self.harnessLabel = harnessLabel
    }

    private func groupName(_ chat: ChatSummary) -> String { chat.account ?? harnessLabel(chat.harness) }

    public var names: [String] {
        Array(Set(chats.map(groupName))).sorted { $0.localizedCaseInsensitiveCompare($1) == .orderedAscending }
    }

    public var activeFilter: String? {
        guard filtering, let filter, names.contains(filter) else { return nil }
        return filter
    }

    public var scoped: [ChatSummary] {
        guard let activeFilter else { return chats }
        return chats.filter { groupName($0) == activeFilter }
    }

    public var visible: [ChatSummary] {
        let ranked = scoped.sorted { a, b in
            if a.busy != b.busy { return a.busy }
            return a.lastActivity > b.lastActivity
        }
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines)
        if !needle.isEmpty {
            return ranked.filter {
                $0.title.localizedCaseInsensitiveContains(needle)
                    || ($0.account ?? "").localizedCaseInsensitiveContains(needle)
            }
        }
        if showAll { return ranked }
        let cutoff = Date.now.addingTimeInterval(-Self.recentWindow)
        return ranked.filter { $0.busy || $0.lastActivity >= cutoff }
    }

    /// A search already shows every match. Otherwise the switch is offered while on, or while chats are left out.
    public var offersShowAll: Bool {
        let searching = !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        return !searching && (showAll || scoped.count > visible.count)
    }

    public var groups: [(name: String, chats: [ChatSummary])] {
        var order: [String] = []
        var groups: [String: [ChatSummary]] = [:]
        for chat in visible {
            let key = groupName(chat)
            if groups[key] == nil { order.append(key) }
            groups[key, default: []].append(chat)
        }
        return order.map { (name: $0, chats: groups[$0] ?? []) }
    }
}

/// A host's chat settings in the standard defaults. A switch is on unless the owner turned it off; the chosen
/// filter is kept for each computer under `filterKeyPrefix` followed by its id.
public protocol ChatPreferences {
    static var filterKeyPrefix: String { get }
}

extension ChatPreferences {
    public static func isOn(_ key: String) -> Bool {
        UserDefaults.standard.object(forKey: key) as? Bool ?? true
    }

    public static func filter(for peerID: String) -> String? {
        UserDefaults.standard.string(forKey: filterKeyPrefix + peerID)
    }

    public static func setFilter(_ value: String?, for peerID: String) {
        UserDefaults.standard.set(value, forKey: filterKeyPrefix + peerID)
    }
}
