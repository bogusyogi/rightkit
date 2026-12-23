import Foundation
import Observation
import RightKitAssistantClient
import RightKitMeshClient

/// What is being written to the agent: the text, where it goes and the files that go with it.
@MainActor @Observable
public final class AgentComposer {
    public enum Target: Hashable, Sendable {
        case auto
        case agent
        case computer
        case act
    }

    public var draft = ""
    public var target = Target.auto
    public var attachments: [AgentAttachment] = []
    public private(set) var addingPhotos = false
    public private(set) var attachProblem: String?

    public init() {}

    public var isEmpty: Bool { draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

    public func effectiveTarget<Responses>(for agent: AgentModel<Responses>) -> Target {
        let ready = agent.readiness == .ready
        if !attachments.isEmpty { return .agent }
        if target == .auto, ready || agent.canAskComputer || agent.canActOnComputer { return .auto }
        if target == .act, agent.canActOnComputer { return .act }
        guard agent.canAskComputer else { return .agent }
        return ready && target == .agent ? .agent : .computer
    }

    public func canCompose<Responses>(for agent: AgentModel<Responses>) -> Bool {
        let ready = agent.readiness == .ready
        return switch effectiveTarget(for: agent) {
        case .auto: ready || agent.canAskComputer || agent.canActOnComputer
        case .agent: ready
        case .computer: agent.canAskComputer
        case .act: agent.canActOnComputer
        }
    }

    /// Sends the draft where it is aimed and clears it.
    public func submit<Responses>(to agent: AgentModel<Responses>) {
        let text = draft
        draft = ""
        switch effectiveTarget(for: agent) {
        case .auto: agent.submit(text)
        case .agent:
            agent.send(text, files: attachments)
            if !attachments.isEmpty { target = .agent }
            attachments = []
            attachProblem = nil
        case .computer: agent.ask(text)
        case .act: agent.act(text)
        }
    }

    /// Files the owner picked where they are; they are not the app's to delete.
    public func attach(files urls: [URL]) {
        attachProblem = nil
        attachments += urls.map { AgentAttachment(url: $0, temporary: false) }
    }

    /// Items the host must first copy into temporary files. `load` gives nil for one it cannot read.
    public func attach<Item: Sendable>(
        _ items: [Item], unreadable: String, load: @escaping @MainActor (Item) async throws -> URL?
    ) {
        addingPhotos = true
        attachProblem = nil
        Task {
            for item in items {
                do {
                    if let url = try await load(item) {
                        attachments.append(AgentAttachment(url: url, temporary: true))
                    } else {
                        attachProblem = unreadable
                    }
                } catch {
                    attachProblem = unreadable
                }
            }
            addingPhotos = false
        }
    }

    public func remove(_ attachment: AgentAttachment, discard: ([URL]) -> Void) {
        attachments.removeAll { $0.id == attachment.id }
        if attachment.temporary { discard([attachment.url]) }
    }
}

/// The entries of one turn.
public struct AgentTurnGroup: Identifiable, Sendable {
    public let id: String
    public private(set) var entries: [AgentEntry]

    /// Neighbouring entries of the same turn, in order.
    public static func grouped(_ entries: [AgentEntry]) -> [AgentTurnGroup] {
        var result: [AgentTurnGroup] = []
        for entry in entries {
            if result.last?.id == entry.turnID {
                result[result.count - 1].entries.append(entry)
            } else {
                result.append(AgentTurnGroup(id: entry.turnID, entries: [entry]))
            }
        }
        return result
    }
}

extension AgentEntry {
    /// A result that is read on demand with its step, not shown in the conversation.
    public var isDetail: Bool {
        guard kind == .result, let presentation else { return false }
        return switch presentation {
        case .rows, .text: true
        case .notice, .receipt: false
        }
    }
}

extension AgentModel {
    /// Everything waiting for the owner: on the computers, with the assistant and in this agent.
    public func waitingOnOwner(assistant: AssistantModel, feeds: [String: ComputerFeed]) -> Int {
        let adminWaiting = feeds.values.reduce(0) { $0 + ($1.admin?.waitingCount ?? 0) }
        return assistant.waitingCount + adminWaiting + gate.pending.count
    }
}
