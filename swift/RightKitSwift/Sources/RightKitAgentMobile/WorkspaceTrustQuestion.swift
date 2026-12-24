// Ask when undecided: a project's first session waits for the person's trust decision.
#if os(iOS) || os(macOS)
import Foundation
import Observation
import RightKitFS

@MainActor
@Observable
public final class WorkspaceTrustQuestion {
    /// The project being asked about. The host presents its question while this is set.
    public var workspace: LocalWorkspace?
    @ObservationIgnored private var waiting: CheckedContinuation<Void, Never>?

    public init() {}

    /// Whether a session may start in `workspace`. An undecided project is asked about first; closing the
    /// question without choosing records nothing and answers false. General chat is not a project and is
    /// never asked about.
    public func settle(
        _ workspace: LocalWorkspace, generalChatSource: String, decisions: LocalWorkspaceTrustStore
    ) async -> Bool {
        guard workspace.source != generalChatSource, decisions.decision(for: workspace.id) == nil else { return true }
        close()
        await withCheckedContinuation { continuation in
            waiting = continuation
            self.workspace = workspace
        }
        return decisions.decision(for: workspace.id) != nil
    }

    /// The host calls this when its question goes away, however it went.
    public func close() {
        workspace = nil
        let continuation = waiting
        waiting = nil
        continuation?.resume()
    }
}
#endif
