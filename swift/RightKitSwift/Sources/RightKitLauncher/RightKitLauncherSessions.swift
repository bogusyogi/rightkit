#if os(macOS)
import Combine
import Foundation
import RightKitPresentation

public struct RightKitLauncherChatPanel: Equatable, Sendable {
    public var id: String
    public var question: String
    public var answer: String?
    public var error: String?
    public var pinned: Bool

    public init(id: String, question: String, answer: String?, error: String?, pinned: Bool) {
        self.id = id
        self.question = question
        self.answer = answer
        self.error = error
        self.pinned = pinned
    }
}

public struct RightKitLauncherAnswer: Sendable {
    public let answer: String
    public let provider: String?

    public init(answer: String, provider: String?) {
        self.answer = answer
        self.provider = provider
    }
}

/// The open question in a launcher: asking, keeping the answer, and composing it for display.
@MainActor
public final class RightKitLauncherAnswerSession: ObservableObject {
    public typealias Request = @MainActor (_ question: String) async throws -> RightKitLauncherAnswer

    @Published public private(set) var panel: RightKitLauncherChatPanel?
    @Published public private(set) var display: ResponseDisplay?
    @Published public private(set) var endRequest = 0

    public let store: RightKitLauncherChatStore
    private let responses = ResponseDocumentCache()
    private let request: Request
    private let failureText: (Error) -> String

    public init(store: RightKitLauncherChatStore, request: @escaping Request,
                failureText: @escaping (Error) -> String) {
        self.store = store
        self.request = request
        self.failureText = failureText
    }

    public func ask(_ question: String) {
        let text = question.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        let id = UUID().uuidString
        panel = RightKitLauncherChatPanel(id: id, question: text, answer: nil, error: nil, pinned: false)
        dropDisplay()
        Task { [weak self] in
            guard let self else { return }
            do {
                let reply = try await self.request(text)
                self.store.add(RightKitLauncherChatEntry(id: id, question: text, answer: reply.answer,
                                                         provider: reply.provider, createdAt: Date(), pinned: false))
                if self.panel?.id == id {
                    self.panel?.answer = reply.answer
                    self.show(panelID: id, answer: reply.answer, provider: reply.provider)
                }
            } catch {
                let message = self.failureText(error)
                if self.panel?.id == id {
                    self.panel?.error = message
                }
            }
        }
    }

    public func open(_ id: String) {
        guard let entry = store.entry(id) else { return }
        panel = RightKitLauncherChatPanel(id: id, question: entry.question, answer: entry.answer,
                                          error: nil, pinned: entry.pinned)
        show(panelID: id, answer: entry.answer, provider: entry.provider)
    }

    /// Takes the panel away without saying anything closed.
    public func reset() {
        if panel != nil { panel = nil }
        dropDisplay()
    }

    /// False when nothing was open.
    public func close() -> Bool {
        guard panel != nil else { return false }
        panel = nil
        dropDisplay()
        return true
    }

    public func togglePinOfOpen() {
        guard let open = panel, let entry = store.entry(open.id) else { return }
        store.setPinned(open.id, !entry.pinned)
        panel?.pinned = !entry.pinned
    }

    public func scrollToEnd() { endRequest += 1 }

    public func document(for panel: RightKitLauncherChatPanel) -> ResponseDocument? {
        guard let display, display.panelID == panel.id, let answer = panel.answer,
              display.revision == ResponseDocumentCache.revision(of: answer) else { return nil }
        return display.document
    }

    public func provider(for panel: RightKitLauncherChatPanel) -> String? {
        guard display?.panelID == panel.id else { return nil }
        let provider = display?.provider?.trimmingCharacters(in: .whitespaces)
        return provider?.isEmpty == false ? provider : nil
    }

    private func show(panelID: String, answer: String, provider: String?) {
        let revision = ResponseDocumentCache.revision(of: answer)
        let cached = responses.cached(panelID: panelID, revision: revision)
        display = ResponseDisplay(panelID: panelID, revision: revision, document: cached, provider: provider)
        guard cached == nil else { return }
        responses.prepare(
            panelID: panelID, answer: answer, revision: revision,
            isCurrent: { [weak self] in
                guard let self, let open = self.panel else { return false }
                return open.id == panelID && open.answer == answer
            },
            publish: { [weak self] document in
                guard let self, self.display?.panelID == panelID, self.display?.revision == revision else { return }
                self.display?.document = document
            })
    }

    private func dropDisplay() {
        responses.cancelPending()
        if display != nil { display = nil }
    }
}

@MainActor
public protocol RightKitLauncherNoteStore: AnyObject {
    func noteText(_ id: String) -> String?
    func saveNoteText(_ id: String, _ text: String)
    func deleteStoredNote(_ id: String)
    func flushNote(_ id: String)
    func flushPendingNotes()
}

/// The note open in an editor. An emptied note is deleted when the editor closes.
@MainActor
public final class RightKitLauncherNoteSession: ObservableObject {
    @Published public private(set) var editingID: String?
    @Published public var text = "" {
        didSet { if let id = editingID, text != oldValue { store.saveNoteText(id, text) } }
    }

    private let store: RightKitLauncherNoteStore

    public init(store: RightKitLauncherNoteStore) {
        self.store = store
    }

    public func open(_ id: String) -> Bool {
        guard let saved = store.noteText(id) else { return false }
        store.flushPendingNotes()
        editingID = id
        text = saved
        return true
    }

    /// False when no note was open.
    public func close() -> Bool {
        guard let id = editingID else { return false }
        if text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            store.deleteStoredNote(id)
        } else {
            store.flushNote(id)
        }
        editingID = nil
        text = ""
        return true
    }

    /// Deletes the open note. False when no note was open.
    public func discard() -> Bool {
        guard let id = editingID else { return false }
        store.deleteStoredNote(id)
        editingID = nil
        text = ""
        return true
    }
}
#endif
