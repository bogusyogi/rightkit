#if !os(watchOS)
import Foundation
import Observation

@MainActor
@Observable
public final class CloudWorkspaceListModel {
    public private(set) var repositories: [CloudRepository] = []
    public private(set) var workspaces: [CloudWorkspace] = []
    public private(set) var errorMessage: String?

    @ObservationIgnored private var watching: Set<String> = []
    @ObservationIgnored private let client: CloudWorkspaceClient
    @ObservationIgnored private let cursorKeyPrefix: String
    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored private let pollSeconds: UInt64
    @ObservationIgnored private let pollCapSeconds: TimeInterval

    private static let terminalStates: Set<String> = ["ready", "active", "failed", "deleted"]

    public init(
        client: CloudWorkspaceClient,
        cursorKeyPrefix: String,
        defaults: UserDefaults = .standard,
        pollSeconds: UInt64 = 1,
        pollCapSeconds: TimeInterval = 120
    ) {
        self.client = client
        self.cursorKeyPrefix = cursorKeyPrefix
        self.defaults = defaults
        self.pollSeconds = pollSeconds
        self.pollCapSeconds = pollCapSeconds
    }

    public var visibleWorkspaces: [CloudWorkspace] { workspaces.filter { $0.state != "deleted" } }

    public static func canStartSession(_ workspace: CloudWorkspace) -> Bool {
        ["ready", "active"].contains(workspace.state)
    }

    /// Why provisioning failed; nil for a workspace that has not failed.
    public static func failure(of workspace: CloudWorkspace) -> String? {
        workspace.state == "failed" ? workspace.error : nil
    }

    private func cursorKey(_ workspaceID: String) -> String { cursorKeyPrefix + workspaceID }

    public func load() async {
        errorMessage = nil
        do {
            workspaces = try await client.workspaces()
        } catch {
            errorMessage = error.localizedDescription
        }
        do {
            repositories = try await client.repositories()
        } catch CloudWorkspaceError.githubNotConnectedOnCloud {
            repositories = []
        } catch {
            repositories = []
            errorMessage = error.localizedDescription
        }
        for workspace in workspaces where ["requested", "provisioning"].contains(workspace.state) {
            Task { await watch(workspace.id) }
        }
    }

    private func replace(_ workspace: CloudWorkspace) {
        if let index = workspaces.firstIndex(where: { $0.id == workspace.id }) {
            workspaces[index] = workspace
        } else {
            workspaces.append(workspace)
        }
    }

    public func provision(_ repository: CloudRepository) async {
        errorMessage = nil
        do {
            let workspace = try await client.provisionOrResume(repository, ref: nil)
            replace(workspace)
            Task { await watch(workspace.id) }
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    private func watch(_ id: String) async {
        guard !watching.contains(id) else { return }
        watching.insert(id)
        defer { watching.remove(id) }
        let key = cursorKey(id)
        var cursor = defaults.integer(forKey: key)
        let deadline = Date().addingTimeInterval(pollCapSeconds)
        while Date() < deadline, !Task.isCancelled {
            do {
                let events = try await client.events(id, after: cursor)
                if let last = events.last?.seq {
                    cursor = last
                    defaults.set(cursor, forKey: key)
                }
                let current = try await client.workspace(id)
                replace(current)
                if Self.terminalStates.contains(current.state) { return }
            } catch {
                errorMessage = error.localizedDescription
                return
            }
            try? await Task.sleep(nanoseconds: pollSeconds * 1_000_000_000)
        }
    }

    public func delete(_ workspace: CloudWorkspace) async {
        errorMessage = nil
        do {
            try await client.delete(workspace.id)
            defaults.removeObject(forKey: cursorKey(workspace.id))
            await load()
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    public func startSession(_ workspace: CloudWorkspace) async -> String? {
        errorMessage = nil
        do {
            return try await client.startSession(workspace.id, title: workspace.fullName)
        } catch {
            errorMessage = error.localizedDescription
            return nil
        }
    }

    /// Starts a session, hands its id to `opened`, then reads the workspace again.
    public func openSession(_ workspace: CloudWorkspace, opened: @MainActor (_ sessionID: String) -> Void) async {
        guard let sessionID = await startSession(workspace) else { return }
        opened(sessionID)
        await refresh(workspace.id)
    }

    public func refresh(_ workspaceID: String) async {
        if let refreshed = try? await client.workspace(workspaceID) { replace(refreshed) }
    }
}
#endif
