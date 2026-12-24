#if os(iOS) || os(macOS)
import RightKitAssistantClient
import RightKitMeshClient
import SwiftUI

/// Whether the owner's inbox and approvals are being read, and from which computers. A change restarts it.
struct OwnerWatch: Equatable, Sendable {
    let watching: Bool
    let computers: [String]

    init(active: Bool, locked: Bool, computers: [String]) {
        watching = FrontWatch(inFront: active, locked: locked).watching
        self.computers = computers
    }
}

private struct OwnerWorkWatch<Responses: AgentEntryRendering>: ViewModifier {
    let agent: AgentModel<Responses>
    let assistant: AssistantModel
    let computers: [String]
    let locked: Bool
    @Environment(\.scenePhase) private var phase

    func body(content: Content) -> some View {
        let watch = OwnerWatch(active: phase == .active, locked: locked, computers: computers)
        content
            .task(id: watch) {
                guard watch.watching else { return }
                Task { await agent.resumePendingAsks(); await agent.flushQueued() }
                await assistant.watchInbox()
            }
            .task(id: watch) {
                guard watch.watching else { return }
                await assistant.watchApprovals()
            }
    }
}

extension View {
    /// Reads the assistant's inbox and approvals only while the app is in front and unlocked, restarting when
    /// the computers change. Each start also resumes the agent's pending questions and sends what it queued.
    @MainActor
    public func watchesOwnerWork<Responses: AgentEntryRendering>(
        agent: AgentModel<Responses>, assistant: AssistantModel, computers: [String], locked: Bool
    ) -> some View {
        modifier(OwnerWorkWatch(agent: agent, assistant: assistant, computers: computers, locked: locked))
    }
}
#endif
