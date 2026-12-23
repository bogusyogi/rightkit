import Foundation
import Observation
import RightKitPresentation

/// The documents the agent's entries are shown as.
public enum AgentResponseDocuments {
    public static func replyDocument(id: String, revision: UInt64, text: String) -> ResponseDocument {
        ResponsePlan.compose(id: id, revision: revision, canonicalText: text,
                             projections: [.text(TextDocument.parse(text))])
    }

    public static func projectionDocument(id: String, revision: UInt64, text: String,
                                          content: ResponseContent) -> ResponseDocument {
        ResponsePlan.compose(id: id, revision: revision, canonicalText: text, projections: [content])
    }

    public static func problemDocument(id: String, revision: UInt64, text: String) -> ResponseDocument {
        projectionDocument(id: id, revision: revision, text: text,
                           content: .notice(DisplayNotice(tone: .problem, message: text)))
    }
}

/// Prepares and holds the document of each entry; replies are parsed off the main actor.
@MainActor @Observable
public final class AgentResponseStore: AgentEntryRendering {
    public private(set) var documents: [UUID: ResponseDocument] = [:]
    @ObservationIgnored private var wanted: [UUID: UInt64] = [:]
    @ObservationIgnored private var jobs: [UUID: Task<Void, Never>] = [:]

    public init() {}

    public func document(for entry: AgentEntry) -> ResponseDocument? {
        guard let document = documents[entry.id], document.revision == entry.revision else { return nil }
        return document
    }

    public func prepare(_ entry: AgentEntry) {
        let key = entry.id
        let revision = entry.revision
        let id = key.uuidString
        let text = entry.text
        wanted[key] = revision
        jobs[key]?.cancel()
        switch entry.kind {
        case .agent:
            jobs[key] = Task { [weak self] in
                let document = await Task.detached(priority: .userInitiated) {
                    AgentResponseDocuments.replyDocument(id: id, revision: revision, text: text)
                }.value
                self?.publish(document, key: key, revision: revision)
            }
        case .result:
            guard let content = entry.presentation else { return }
            publish(AgentResponseDocuments.projectionDocument(id: id, revision: revision, text: text, content: content),
                    key: key, revision: revision)
        case .problem:
            publish(AgentResponseDocuments.problemDocument(id: id, revision: revision, text: text),
                    key: key, revision: revision)
        case .owner, .note, .step, .stopped:
            break
        }
    }

    private func publish(_ document: ResponseDocument, key: UUID, revision: UInt64) {
        guard !Task.isCancelled, wanted[key] == revision else { return }
        documents[key] = document
        jobs[key] = nil
    }
}
