#if !os(watchOS)
import Foundation
import Observation
import RightKitAgentClient

@MainActor
enum LocalTranscriptProjector {
    static func merge(
        _ projected: DisplayEventMessage, event: ProtocolEvent, into messages: inout [TranscriptMessage],
        approvalRequested: () -> Void
    ) {
        let id = projected.toolCallId.map { "tool-\($0)" } ?? "seq-\(event.seq)"
        if projected.role == .approval, messages.firstIndex(where: { $0.id == id }) == nil {
            approvalRequested()
        }

        var row = TranscriptMessage(
            id: id,
            role: projected.role,
            text: projected.text,
            toolCallId: projected.toolCallId,
            diff: projected.diff,
            toolActivity: projected.toolActivity,
            interaction: projected.interaction
        )

        if let index = messages.firstIndex(where: { $0.id == id }) {
            if var activity = row.toolActivity ?? messages[index].toolActivity {
                if event.kind == "toolResultAdded" {
                    if projected.role == .error {
                        activity.apply(.failed(message: projected.text, output: projected.text))
                    } else {
                        activity.apply(.succeeded(output: projected.text))
                    }
                }
                row.toolActivity = activity
            }
            messages[index] = row
        } else {
            messages.append(row)
        }
    }
}

@MainActor
@Observable
final class LocalTranscriptFeed {
    private(set) var messages: [TranscriptMessage] = []
    private(set) var lastTurnStopped = false
    private(set) var interruptionRequested = false
    @ObservationIgnored private let interactions: LocalPendingInteractions
    @ObservationIgnored private let persistence: LocalSessionPersistence
    @ObservationIgnored private let signal: @MainActor (AgentConversationSignal) -> Void

    init(
        interactions: LocalPendingInteractions, persistence: LocalSessionPersistence,
        signal: @escaping @MainActor (AgentConversationSignal) -> Void
    ) {
        self.interactions = interactions
        self.persistence = persistence
        self.signal = signal
    }

    func load(_ history: [TranscriptMessage]) {
        messages = history
    }

    func clearTurnFlags() {
        lastTurnStopped = false
        interruptionRequested = false
    }

    func requestInterruption() {
        interruptionRequested = true
    }

    func markStopped() {
        lastTurnStopped = true
    }

    func append(role: MessageRole, text: String, id: String? = nil) {
        if role == .error { signal(.errorShown) }
        messages.append(
            TranscriptMessage(id: id ?? "local-\(UUID().uuidString)", role: role, text: text)
        )
    }

    func resolveInteraction(toolCallId id: String, approved: Bool) {
        guard let index = messages.firstIndex(where: { $0.toolCallId == id }) else { return }
        messages[index].interaction?.resolve(approved: approved)
    }

    func ingest(
        _ events: [ProtocolEvent], session: String?, onScreen: Bool, steerMessageID: (String) -> String?
    ) {
        for event in events {
            if event.kind == "usageUpdated" { persistence.recordUsage(event, session: session); continue }
            interactions.observe(event)
            if event.kind == "humanSteeringInjected", ["steer", "reprompt"].contains(event.injectedBy),
               let text = event.text {
                append(role: .user, text: text, id: steerMessageID(text))
                continue
            }
            guard let projected = event.displayMessage() else { continue }
            if interruptionRequested, projected.role == .error, projected.text.hasPrefix("Interrupted:") {
                lastTurnStopped = true
                continue
            }
            persistence.notifyIfInputNeeded(event, onScreen: onScreen)
            LocalTranscriptProjector.merge(projected, event: event, into: &messages) {
                signal(.approvalRequested)
            }
        }
    }
}
#endif
