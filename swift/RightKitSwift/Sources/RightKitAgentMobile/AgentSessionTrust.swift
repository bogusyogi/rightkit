// Trust rules of a session: undecided is untrusted, a revoke closes the engine at once, and a grant waits
// for the next turn.
#if os(iOS) || os(macOS)
import Foundation
import RightKitFS

/// What the open engine was launched with.
struct AgentLaunchedTrust: Equatable {
    let sessionID: String
    let workspaceID: String
    let trust: String
}

@MainActor
enum AgentSessionTrust {
    enum Change: Equatable { case keep, relaunch, relaunchAfterTurn }

    /// Only a recorded "trusted" is trusted.
    static func current(for workspaceID: String, _ decisions: LocalWorkspaceTrustStore) -> String {
        decisions.isTrusted(workspaceID) ? LocalWorkspaceTrustStore.trusted : LocalWorkspaceTrustStore.untrusted
    }

    /// Runs `prepare`, everything a launch waits for, and only then reads the decision and opens the engine
    /// with it. Nothing opens when a newer launch has taken over.
    static func open<Prepared>(
        _ workspaceID: String, decisions: LocalWorkspaceTrustStore, isCurrent: @MainActor () -> Bool,
        prepare: @MainActor () async throws -> Prepared,
        engine: @MainActor (Prepared, String) async throws -> Void
    ) async throws {
        let prepared = try await prepare()
        guard isCurrent() else { return }
        try await engine(prepared, current(for: workspaceID, decisions))
    }

    /// What an engine launched with `launched` does when the decision becomes `current`.
    static func change(from launched: String, to current: String, turnActive: Bool) -> Change {
        if launched == current { return .keep }
        return turnActive && current == LocalWorkspaceTrustStore.trusted ? .relaunchAfterTurn : .relaunch
    }
}
#endif
