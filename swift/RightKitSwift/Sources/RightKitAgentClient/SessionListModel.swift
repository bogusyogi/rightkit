#if !os(watchOS)
import Foundation
import Observation
import RightKitStore

/// The host's wording for the session list.
public struct SessionListLabels: Sendable {
    public let noComputer: String
    public let loadFailed: String
    public let widgetUnavailable: String
    public let answerFailed: String

    public init(noComputer: String, loadFailed: String, widgetUnavailable: String, answerFailed: String) {
        self.noComputer = noComputer
        self.loadFailed = loadFailed
        self.widgetUnavailable = widgetUnavailable
        self.answerFailed = answerFailed
    }
}

/// One section of the list. `group` is nil when no session reports a chat state.
public struct SessionListSection {
    public let group: SessionInboxGroup?
    public let sessions: [SessionSummary]
}

/// A computer's sessions, its pending cards, and the widget snapshot written from both.
@MainActor
@Observable
public final class SessionListModel {
    public private(set) var sessions: [SessionSummary] = []
    public private(set) var connected = false
    public private(set) var errorMessage: String?
    public let pending: SessionPendingDock

    @ObservationIgnored private let labels: SessionListLabels
    @ObservationIgnored private let widgets: SessionWidgetSnapshotStore

    public init(labels: SessionListLabels, widgets: SessionWidgetSnapshotStore) {
        self.labels = labels
        self.widgets = widgets
        pending = SessionPendingDock(failureMessage: labels.answerFailed)
    }

    public var sections: [SessionListSection] {
        guard sessions.contains(where: { $0.chatState != nil }) else {
            return sessions.isEmpty ? [] : [SessionListSection(group: nil, sessions: sessions)]
        }
        return SessionInboxGroup.allCases.map { group in
            SessionListSection(group: group, sessions: sessions.filter { Self.inboxGroup(of: $0) == group })
        }.filter { !$0.sessions.isEmpty }
    }

    public var distinctRoots: [String] {
        var seen = Set<String>()
        return sessions.compactMap { session in
            guard let root = session.workspaceRoot, !root.isEmpty, seen.insert(root).inserted else {
                return nil
            }
            return root
        }
    }

    public func load(using client: (any DaemonClienting)?, runtimeLabel: String?) async {
        guard let client else {
            errorMessage = labels.noComputer
            connected = false
            sessions = []
            pending.clear()
            return
        }
        connected = await client.health()
        do {
            sessions = Self.newestFirst(try await client.listSessions())
            errorMessage = nil
        } catch {
            errorMessage = labels.loadFailed
            return
        }
        await pending.refresh(sessions: sessions, using: client)
        do {
            try publishWidgetSnapshot(runtimeLabel: runtimeLabel)
        } catch {
            errorMessage = labels.widgetUnavailable
        }
    }

    /// Re-reads every five seconds while any session reports a chat state, until the task is cancelled.
    public func followChanges(
        client: @MainActor () -> (any DaemonClienting)?, runtimeLabel: @MainActor () -> String?
    ) async {
        while !Task.isCancelled {
            try? await Task.sleep(for: .seconds(5))
            guard !Task.isCancelled, sessions.contains(where: { $0.chatState != nil }),
                  let client = client(),
                  let listed = try? await client.listSessions()
            else { continue }
            let latest = Self.newestFirst(listed)
            let shown = pending.items.map(\.id)
            await pending.refresh(sessions: latest, using: client)
            guard !Task.isCancelled,
                  latest != sessions || shown != pending.items.map(\.id) else { continue }
            sessions = latest
            try? publishWidgetSnapshot(runtimeLabel: runtimeLabel())
        }
    }

    /// Replaces the list without touching the error or connection state; a failed read keeps what is shown.
    public func reloadList(using client: any DaemonClienting) async {
        if let listed = try? await client.listSessions() {
            sessions = Self.newestFirst(listed)
        }
    }

    /// The new session's id, after the list was read again; nil when the computer refused.
    public func create(
        title: String, workspaceRoot: String, using client: any DaemonClienting, runtimeLabel: String?
    ) async -> String? {
        do {
            let id = try await client.createSession(title: title, workspaceRoot: workspaceRoot)
            await load(using: client, runtimeLabel: runtimeLabel)
            return id
        } catch {
            return nil
        }
    }

    /// Takes the sessions off the list at once, then deletes them and reads the list again.
    public func delete(_ doomed: [SessionSummary], using client: any DaemonClienting, runtimeLabel: String?) {
        sessions.removeAll { session in doomed.contains { $0.id == session.id } }
        Task {
            for session in doomed {
                try? await client.deleteSession(id: session.id)
            }
            await load(using: client, runtimeLabel: runtimeLabel)
        }
    }

    private func publishWidgetSnapshot(runtimeLabel: String?) throws {
        let attentionIDs = Set(pending.items.map(\.sessionID))
        let needsYouIDs = sessions.filter { Self.inboxGroup(of: $0) == .needsYou }.map(\.id)
        let workingIDs = sessions.filter { Self.inboxGroup(of: $0) == .working }.map(\.id)
        try widgets.write(
            sessions: sessions.map {
                WidgetSession(
                    id: $0.id,
                    title: $0.title,
                    project: Self.projectName(from: $0.workspaceRoot),
                    updatedAt: $0.updatedAt
                )
            },
            attentionSessionIDs: attentionIDs.union(needsYouIDs),
            workingSessionIDs: Set(workingIDs),
            runtimeLabel: runtimeLabel
        )
    }

    private static func newestFirst(_ sessions: [SessionSummary]) -> [SessionSummary] {
        sessions.sorted { ($0.updatedAt ?? "") > ($1.updatedAt ?? "") }
    }

    private static func inboxGroup(of session: SessionSummary) -> SessionInboxGroup {
        if session.chatState?.needsYou == true { return .needsYou }
        return session.chatState?.state == "working" ? .working : .settled
    }

    private static func projectName(from root: String?) -> String? {
        guard var root, !root.isEmpty else { return nil }
        while root.hasSuffix("/") { root.removeLast() }
        let name = root.split(separator: "/").last.map(String.init)
        return name?.isEmpty == false ? name : nil
    }
}

extension SessionListModel {
    /// The failure that replaces the list. With sessions on screen they stay.
    public var blockingErrorMessage: String? { sessions.isEmpty ? errorMessage : nil }
}
#endif
