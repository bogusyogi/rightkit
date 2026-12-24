// Per-workspace trust decisions, persisted in UserDefaults.
import Foundation
import Observation

@MainActor
@Observable
public final class LocalWorkspaceTrustStore {
    public static let defaultsKey = "workspace.trust.v1"
    public nonisolated static let trusted = "trusted"
    public nonisolated static let untrusted = "untrusted"

    private(set) var decisions: [String: String]
    @ObservationIgnored private let defaults: UserDefaults

    public init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        if let data = defaults.data(forKey: Self.defaultsKey),
           let stored = try? JSONDecoder().decode([String: String].self, from: data) {
            decisions = stored
        } else {
            decisions = [:]
        }
    }

    public func decision(for workspaceId: String) -> String? {
        decisions[workspaceId]
    }

    public func record(_ decision: String, for workspaceId: String) {
        guard decision == Self.trusted || decision == Self.untrusted else { return }
        decisions[workspaceId] = decision
        persist()
    }

    public func forget(workspaceId: String) {
        guard decisions.removeValue(forKey: workspaceId) != nil else { return }
        persist()
    }

    private func persist() {
        guard let data = try? JSONEncoder().encode(decisions) else { return }
        defaults.set(data, forKey: Self.defaultsKey)
    }
}

extension LocalWorkspaceTrustStore {
    public func isTrusted(_ workspaceId: String) -> Bool { decision(for: workspaceId) == Self.trusted }
}
