#if !os(watchOS)
import Foundation
import Observation

@MainActor
@Observable
public final class CloudWorkspaceProvisioningViewModel {
    public private(set) var forge: DaemonForgeConnection?
    public private(set) var installations: [DaemonForgeInstallation] = []
    public private(set) var repositories: [DaemonForgeRepository] = []
    public var selectedInstallationId: Int?
    public var selectedRepository: DaemonForgeRepository?
    public var ref: String = ""
    public var shallow: Bool = false
    public private(set) var workspace: DaemonCloudWorkspace?
    public private(set) var events: [DaemonCloudWorkspaceEvent] = []
    public private(set) var errorMessage: String?
    public private(set) var isLoading = false
    public private(set) var isCreating = false

    @ObservationIgnored private let rememberedKey: String
    @ObservationIgnored private let labels: CloudWorkspaceProvisioningLabels
    @ObservationIgnored private let client: any DaemonCloudClienting
    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored private let pollInterval: Duration
    @ObservationIgnored private var lastSeq = 0
    @ObservationIgnored private var isTracking = false

    public init(
        client: any DaemonCloudClienting,
        rememberedKey: String,
        labels: CloudWorkspaceProvisioningLabels = CloudWorkspaceProvisioningLabels(),
        defaults: UserDefaults = .standard,
        pollInterval: Duration = .seconds(1)
    ) {
        self.client = client
        self.rememberedKey = rememberedKey
        self.labels = labels
        self.defaults = defaults
        self.pollInterval = pollInterval
    }

    public var forgeStatusText: String {
        guard let forge else { return labels.statusDisconnected }
        switch forge.state {
        case .disconnected: return labels.statusDisconnected
        case .pending: return labels.statusPending
        case .connected:
            if let login = forge.login, !login.isEmpty { return labels.statusConnectedAs(login) }
            return labels.statusConnected
        case .unknown: return labels.statusUnknown
        }
    }

    public var canCreate: Bool {
        guard forge?.state == .connected, selectedRepository != nil, !isCreating else { return false }
        guard let workspace else { return true }
        return workspace.state == .failed || workspace.state == .deleted
    }

    /// The device-code page, only when it is GitHub's own over HTTPS.
    public static func gitHubVerificationURL(_ string: String) -> URL? {
        guard let url = URL(string: string),
              url.scheme?.lowercased() == "https",
              url.host?.lowercased() == "github.com"
        else { return nil }
        return url
    }

    public func repositories(matching search: String) -> [DaemonForgeRepository] {
        let query = search.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !query.isEmpty else { return repositories }
        return repositories.filter { $0.fullName.localizedCaseInsensitiveContains(query) }
    }

    public var canStartSession: Bool {
        workspace?.state == .ready || workspace?.state == .active
    }

    private static let disconnectedForge = DaemonForgeConnection(
        id: "github", state: .disconnected, login: nil, pending: nil, lastError: nil
    )
}

extension CloudWorkspaceProvisioningViewModel {
    public func refreshForge() async {
        isLoading = true
        defer { isLoading = false }
        do {
            let all = try await client.forges()
            forge = all.first { $0.id == "github" } ?? Self.disconnectedForge
            errorMessage = nil
        } catch {
            errorMessage = message(for: error)
            return
        }
        if forge?.state == .connected {
            await loadCatalog()
        } else {
            clearCatalog()
        }
    }

    public func connectGitHub() async {
        do {
            _ = try await client.connectGitHub()
        } catch {
            if DaemonCloudError.code(from: error) != "connect_pending" {
                errorMessage = message(for: error)
                return
            }
        }
        await refreshForge()
    }

    public func disconnectGitHub() async {
        do {
            try await client.disconnectGitHub()
            clearCatalog()
        } catch {
            errorMessage = message(for: error)
            return
        }
        await refreshForge()
    }

    public func loadCatalog() async {
        do {
            let loadedInstallations = try await client.installations()
            installations = loadedInstallations
            if let selected = selectedInstallationId,
               !loadedInstallations.contains(where: { $0.id == selected }) {
                selectedInstallationId = nil
            }
            let loaded = try await client.repositories(installationId: selectedInstallationId)
            repositories = loaded
            if let selected = selectedRepository, !loaded.contains(selected) {
                selectedRepository = nil
            }
        } catch {
            switch DaemonCloudError.code(from: error) {
            case "github_not_connected":
                forge = Self.disconnectedForge
                clearCatalog()
            case "github_reconnect_required":
                clearCatalog()
                errorMessage = labels.reconnectRequired
            default:
                errorMessage = message(for: error)
            }
        }
    }

    public func createWorkspace() async {
        guard canCreate, let repository = selectedRepository else { return }
        isCreating = true
        let trimmed = ref.trimmingCharacters(in: .whitespacesAndNewlines)
        let request = DaemonCloudWorkspaceRequest(
            repositoryId: repository.providerId,
            installationId: repository.installationId,
            ref: trimmed.isEmpty ? nil : trimmed,
            shallow: shallow ? true : nil
        )
        do {
            let created = try await client.createWorkspace(request)
            workspace = created
            events = []
            lastSeq = 0
            errorMessage = nil
            defaults.set(created.id, forKey: rememberedKey)
            isCreating = false
        } catch {
            isCreating = false
            switch DaemonCloudError.code(from: error) {
            case "github_not_connected":
                forge = Self.disconnectedForge
                clearCatalog()
            case "github_reconnect_required":
                errorMessage = labels.reconnectRequired
            case "workspace_limit":
                errorMessage = labels.workspaceLimit
            default:
                errorMessage = message(for: error)
            }
            return
        }
        await trackProvisioning()
    }

    public func trackProvisioning() async {
        guard !isTracking else { return }
        isTracking = true
        defer { isTracking = false }
        var transientShown = false
        polling: while !Task.isCancelled, workspace?.state.isSettled == false {
            guard let id = workspace?.id else { break }
            switch await pollWorkspace(id: id, transientShown: &transientShown) {
            case .proceed:
                break
            case .finish:
                break polling
            case .abort:
                return
            }
            do {
                try await Task.sleep(for: pollInterval)
            } catch {
                break
            }
        }
        guard let id = workspace?.id, !Task.isCancelled else { return }
        try? await appendEvents(id: id)
        if workspace?.state == .deleted {
            defaults.removeObject(forKey: rememberedKey)
        }
    }

    private enum PollStep {
        case proceed
        case finish
        case abort
    }

    private func pollWorkspace(id: String, transientShown: inout Bool) async -> PollStep {
        do {
            try await appendEvents(id: id)
            let latest = try await client.workspace(id: id)
            workspace = latest
            if transientShown {
                errorMessage = nil
                transientShown = false
            }
            return .proceed
        } catch {
            if isCancellation(error) { return .finish }
            if isTransient(error) {
                if !transientShown {
                    errorMessage = message(for: error)
                    transientShown = true
                }
                return .proceed
            }
            if case DaemonError.http(404, _) = error {
                forgetWorkspace()
            }
            errorMessage = message(for: error)
            return .abort
        }
    }

    public func resumeRememberedWorkspace() async {
        guard workspace == nil, let id = defaults.string(forKey: rememberedKey) else { return }
        do {
            let remembered = try await client.workspace(id: id)
            if remembered.state == .deleted {
                defaults.removeObject(forKey: rememberedKey)
                return
            }
            workspace = remembered
            events = []
            lastSeq = 0
            if remembered.state.isSettled {
                try? await appendEvents(id: id)
            } else {
                await trackProvisioning()
            }
        } catch {
            if case DaemonError.http(404, _) = error {
                defaults.removeObject(forKey: rememberedKey)
            } else if !isCancellation(error) {
                errorMessage = message(for: error)
            }
        }
    }

    public func startSession() async -> String? {
        guard let current = workspace else { return nil }
        do {
            let bound = try await client.createSession(workspaceId: current.id, title: current.fullName)
            if let refreshed = try? await client.workspace(id: current.id) {
                workspace = refreshed
            }
            errorMessage = nil
            return bound.id
        } catch {
            if DaemonCloudError.code(from: error) == "workspace_not_ready" {
                errorMessage = labels.workspaceNotReady
            } else {
                errorMessage = message(for: error)
            }
            return nil
        }
    }

    public func deleteWorkspace() async {
        guard let current = workspace else { return }
        do {
            try await client.deleteWorkspace(id: current.id)
        } catch {
            if case DaemonError.http(404, _) = error {
                forgetWorkspace()
            } else {
                errorMessage = message(for: error)
            }
            return
        }
        do {
            workspace = try await client.workspace(id: current.id)
            errorMessage = nil
        } catch {
            if case DaemonError.http(404, _) = error {
                forgetWorkspace()
            } else {
                errorMessage = message(for: error)
            }
            return
        }
        if workspace?.state == .deleted {
            defaults.removeObject(forKey: rememberedKey)
        } else {
            await trackProvisioning()
        }
    }
}

extension CloudWorkspaceProvisioningViewModel {
    private func clearCatalog() {
        installations = []
        repositories = []
        selectedInstallationId = nil
        selectedRepository = nil
    }

    private func forgetWorkspace() {
        workspace = nil
        events = []
        lastSeq = 0
        defaults.removeObject(forKey: rememberedKey)
    }

    private func appendEvents(id: String) async throws {
        let fetched = try await client.workspaceEvents(id: id, after: lastSeq)
        let fresh = fetched.filter { $0.seq > lastSeq }
        guard !fresh.isEmpty else { return }
        events += fresh
        lastSeq = events.last?.seq ?? lastSeq
    }

    private func isCancellation(_ error: Error) -> Bool {
        if error is CancellationError { return true }
        if case DaemonError.cancelled = error { return true }
        return false
    }

    private func isTransient(_ error: Error) -> Bool {
        if case DaemonError.transport = error { return true }
        if case let DaemonError.http(status, _) = error, status >= 500 { return true }
        return false
    }

    private func message(for error: Error) -> String {
        switch DaemonCloudError.code(from: error) {
        case "github_not_connected": return labels.notConnected
        case "github_reconnect_required": return labels.reconnectRequired
        case "workspace_not_ready": return labels.workspaceNotReady
        case "workspace_limit": return labels.workspaceLimit
        case "connect_pending": return labels.connectPending
        default: break
        }
        switch error {
        case let DaemonError.http(status, _): return labels.httpError(status)
        case DaemonError.transport: return labels.unreachable
        case DaemonError.decoding: return labels.unreadableReply
        case DaemonError.notConfigured: return labels.notConfigured
        default: return labels.unknownError
        }
    }
}
#endif
