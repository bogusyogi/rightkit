#if !os(watchOS)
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
    /// The project whose question is open, until the host says it has gone.
    @ObservationIgnored private var askedID: String?
    @ObservationIgnored private var waiting: [CheckedContinuation<Void, Never>] = []

    public init() {}

    /// Whether a session may start in `workspace`. An undecided project is asked about first; closing the
    /// question without choosing records nothing and answers false. General chat is not a project and is
    /// never asked about. An open question is never replaced, so its dismissal cannot close another: the
    /// same project joins it and another project is answered false.
    public func settle(
        _ workspace: LocalWorkspace, generalChatSource: String, decisions: LocalWorkspaceTrustStore
    ) async -> Bool {
        guard workspace.source != generalChatSource, decisions.decision(for: workspace.id) == nil else { return true }
        guard askedID == nil || askedID == workspace.id else { return false }
        await withCheckedContinuation { continuation in
            waiting.append(continuation)
            if askedID == nil {
                askedID = workspace.id
                self.workspace = workspace
            }
        }
        return decisions.decision(for: workspace.id) != nil
    }

    /// The host calls this when its question goes away, however it went.
    public func close() {
        workspace = nil
        askedID = nil
        let continuations = waiting
        waiting = []
        continuations.forEach { $0.resume() }
    }
}
#endif
#endif
