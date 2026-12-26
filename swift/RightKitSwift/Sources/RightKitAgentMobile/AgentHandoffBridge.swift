#if !os(watchOS)
import Foundation
import RightKitCredentials
import RightKitGitHub
import RightKitFS
import RightKitAgentClient

/// The words a handoff reports; the host supplies them.
public struct AgentHandoffLabels: Sendable {
    public var hostLabel: String
    public var sessionMissing: String
    public var workspaceMissing: String
    public var nothingToMove: String
    public var targetName: @Sendable (_ kind: DaemonConfig.TargetKind) -> String
    public var notPaired: @Sendable (_ kind: String) -> String
    public var notGitHubRepository: String
    public var cloudCannotReach: @Sendable (_ repository: String) -> String
    public var cloudWorkspaceState: @Sendable (_ state: String) -> String
    public var cloudNotReady: String
    public var commitMismatch: @Sendable (_ resolved: String, _ pushed: String) -> String
    public var noCheckoutPath: String
    public var invalidAddress: @Sendable (_ endpoint: String) -> String
    public var notHTTP: @Sendable (_ endpoint: String) -> String
    public var refused: @Sendable (_ endpoint: String, _ status: Int, _ detail: String?) -> String
    public var onlyLocalSource: String
    public var uncommitted: @Sendable (_ files: Int) -> String
    public var notPushed: @Sendable (_ reason: String) -> String
    public var noCommits: String
    public var noDestination: String
    public var pushedSummary: @Sendable (_ branch: String?, _ head: String) -> String
    public var notPrepared: String
    public var emptyPackage: String
    public var packageMissing: String
    public var destinationRequired: String
    public var chooseFolder: @Sendable (_ endpoint: String) -> String

    public init(
        hostLabel: String,
        sessionMissing: String,
        workspaceMissing: String,
        nothingToMove: String,
        targetName: @escaping @Sendable (DaemonConfig.TargetKind) -> String,
        notPaired: @escaping @Sendable (String) -> String,
        notGitHubRepository: String,
        cloudCannotReach: @escaping @Sendable (String) -> String,
        cloudWorkspaceState: @escaping @Sendable (String) -> String,
        cloudNotReady: String,
        commitMismatch: @escaping @Sendable (String, String) -> String,
        noCheckoutPath: String,
        invalidAddress: @escaping @Sendable (String) -> String,
        notHTTP: @escaping @Sendable (String) -> String,
        refused: @escaping @Sendable (String, Int, String?) -> String,
        onlyLocalSource: String,
        uncommitted: @escaping @Sendable (Int) -> String,
        notPushed: @escaping @Sendable (String) -> String,
        noCommits: String,
        noDestination: String,
        pushedSummary: @escaping @Sendable (String?, String) -> String,
        notPrepared: String,
        emptyPackage: String,
        packageMissing: String,
        destinationRequired: String,
        chooseFolder: @escaping @Sendable (String) -> String
    ) {
        self.hostLabel = hostLabel
        self.sessionMissing = sessionMissing
        self.workspaceMissing = workspaceMissing
        self.nothingToMove = nothingToMove
        self.targetName = targetName
        self.notPaired = notPaired
        self.notGitHubRepository = notGitHubRepository
        self.cloudCannotReach = cloudCannotReach
        self.cloudWorkspaceState = cloudWorkspaceState
        self.cloudNotReady = cloudNotReady
        self.commitMismatch = commitMismatch
        self.noCheckoutPath = noCheckoutPath
        self.invalidAddress = invalidAddress
        self.notHTTP = notHTTP
        self.refused = refused
        self.onlyLocalSource = onlyLocalSource
        self.uncommitted = uncommitted
        self.notPushed = notPushed
        self.noCommits = noCommits
        self.noDestination = noDestination
        self.pushedSummary = pushedSummary
        self.notPrepared = notPrepared
        self.emptyPackage = emptyPackage
        self.packageMissing = packageMissing
        self.destinationRequired = destinationRequired
        self.chooseFolder = chooseFolder
    }
}

/// Moves a session held on this device to a cloud endpoint or a paired computer.
public enum AgentHandoffBridge {
    struct Failure: LocalizedError {
        let message: String
        init(_ message: String) { self.message = message }
        var errorDescription: String? { message }
    }

    private struct Prepared: Sendable {
        let root: URL
        let workspaceName: String
        let remoteURL: String?
        let headSha: String
        let branch: String?
        var packageJson: String?
    }

    private final class PreparedBox: @unchecked Sendable {
        private let lock = NSLock()
        private var values: [String: Prepared] = [:]

        func get(_ id: String) -> Prepared? {
            lock.lock()
            defer { lock.unlock() }
            return values[id]
        }

        func set(_ id: String, _ value: Prepared) {
            lock.lock()
            values[id] = value
            lock.unlock()
        }
    }

    @MainActor private final class StoreBox {
        weak var store: LocalHandoffStore?
    }

    @MainActor
    public static func makeStore(
        sessions: AgentSessionStore<TranscriptMessage, UsageState>,
        workspaces: LocalWorkspaceStore,
        daemonConfig: @escaping @MainActor @Sendable (DaemonConfig.TargetKind) -> DaemonConfig?,
        github: GitHubAccountStore,
        gate: AppLockGate,
        runtime: LocalRuntimeBridge,
        git: LocalGitService,
        source: String,
        labels: AgentHandoffLabels,
        describe: @escaping @Sendable (LocalHandoffStore.Problem) -> String,
        interruptSession: (@MainActor @Sendable (_ sessionID: String) async -> Void)? = nil,
        chooseComputerWorkspaceRoot: (@MainActor @Sendable () async -> String?)? = nil
    ) -> LocalHandoffStore {
        let storeBox = StoreBox()
        let environment = Environment(
            sessions: sessions,
            workspaces: workspaces,
            daemonConfig: daemonConfig,
            github: github,
            gate: gate,
            runtime: runtime,
            git: git,
            source: source,
            labels: labels,
            interruptSession: interruptSession,
            chooseComputerWorkspaceRoot: chooseComputerWorkspaceRoot,
            prepared: PreparedBox(),
            storeBox: storeBox
        )

        let bridge = LocalHandoffStore.Bridge(
            quiesceSource: { sessionID, source in
                try await environment.quiesce(sessionID, source: source)
            },
            exportPackage: { sessionID in
                try await environment.exportPackage(sessionID)
            },
            resumeAtDestination: { sessionID, destination, _ in
                try await environment.resume(sessionID, destination: destination)
            }
        )
        let store = LocalHandoffStore(bridge: bridge, describe: describe)
        storeBox.store = store
        return store
    }

    private struct SessionContext: Sendable {
        let root: URL
        let workspaceName: String
        let title: String
    }

    @MainActor
    private static func sessionContext(
        _ sessionID: String, sessions: AgentSessionStore<TranscriptMessage, UsageState>, workspaces: LocalWorkspaceStore,
        labels: AgentHandoffLabels
    ) throws -> SessionContext {
        guard let record = sessions.record(id: sessionID) else {
            throw Failure(labels.sessionMissing)
        }
        guard let workspace = workspaces.workspaces.first(where: { $0.id == record.workspaceId }) else {
            throw Failure(labels.workspaceMissing)
        }
        return SessionContext(root: workspaces.url(for: workspace), workspaceName: workspace.name, title: record.title)
    }

    @MainActor
    private static func transcript(
        _ sessionID: String, sessions: AgentSessionStore<TranscriptMessage, UsageState>, labels: AgentHandoffLabels
    ) throws -> [ImportedMessage] {
        guard let record = sessions.record(id: sessionID) else {
            throw Failure(labels.sessionMissing)
        }
        let messages = record.messages.compactMap { message -> ImportedMessage? in
            guard message.role == .user || message.role == .assistant,
                  !message.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            else { return nil }
            return ImportedMessage(role: message.role.rawValue, text: message.text)
        }
        guard !messages.isEmpty else { throw Failure(labels.nothingToMove) }
        return messages
    }

    private static func cloudCheckout(
        config: DaemonConfig, state: Prepared, labels: AgentHandoffLabels
    ) async throws -> String {
        guard let remote = state.remoteURL, let identity = GitHubRepositoryIdentity.parse(remoteURL: remote) else {
            throw Failure(labels.notGitHubRepository)
        }
        let wanted = "\(identity.owner)/\(identity.repository)".lowercased()
        let client = CloudWorkspaceClient(config: config)
        guard let repository = try await client.repositories().first(where: { $0.fullName.lowercased() == wanted }) else {
            throw Failure(labels.cloudCannotReach(wanted))
        }

        var workspace = try await client.provisionOrResume(repository, ref: state.headSha)
        let deadline = Date().addingTimeInterval(120)
        while !["ready", "active"].contains(workspace.state) {
            if ["failed", "deleting", "deleted"].contains(workspace.state) {
                throw Failure(workspace.error ?? labels.cloudWorkspaceState(workspace.state))
            }
            guard Date() < deadline else { throw Failure(labels.cloudNotReady) }
            try await Task.sleep(for: .seconds(1))
            workspace = try await client.workspace(workspace.id)
        }
        if let resolved = workspace.resolvedCommit, resolved != state.headSha {
            throw Failure(labels.commitMismatch(String(resolved.prefix(7)), String(state.headSha.prefix(7))))
        }
        guard let checkout = workspace.checkoutPath, !checkout.isEmpty else {
            throw Failure(labels.noCheckoutPath)
        }
        return checkout
    }

    private struct ImportedMessage: Encodable, Sendable {
        let role: String
        let text: String
    }

    private static func importSession(
        config: DaemonConfig, id: String, title: String, workspaceRoot: String, messages: [ImportedMessage],
        source: String, labels: AgentHandoffLabels
    ) async throws {
        struct Body: Encodable {
            let id: String
            let title: String
            let workspaceRoot: String
            let source: String
            let messages: [ImportedMessage]
        }
        guard let url = URL(string: config.base + "/sessions/import") else {
            throw Failure(labels.invalidAddress(config.label))
        }
        var request = URLRequest(url: url)
        request.httpMethod = "POST"
        request.timeoutInterval = 30
        request.setValue("Bearer \(config.token)", forHTTPHeaderField: "Authorization")
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.httpBody = try JSONEncoder().encode(Body(
            id: id, title: title, workspaceRoot: workspaceRoot, source: source, messages: messages))
        let (data, response) = try await URLSession.shared.data(for: request)
        guard let http = response as? HTTPURLResponse else {
            throw Failure(labels.notHTTP(config.label))
        }
        guard (200..<300).contains(http.statusCode) else {
            struct ErrorBody: Decodable { let error: String?; let message: String? }
            let detail = (try? JSONDecoder().decode(ErrorBody.self, from: data)).flatMap { $0.error ?? $0.message }
            throw Failure(labels.refused(config.label, http.statusCode, detail))
        }
    }

    private static func describe(_ error: Error) -> String {
        (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
    }
}

extension AgentHandoffBridge {
    private struct Environment: Sendable {
        let sessions: AgentSessionStore<TranscriptMessage, UsageState>
        let workspaces: LocalWorkspaceStore
        let daemonConfig: @MainActor @Sendable (DaemonConfig.TargetKind) -> DaemonConfig?
        let github: GitHubAccountStore
        let gate: AppLockGate
        let runtime: LocalRuntimeBridge
        let git: LocalGitService
        let source: String
        let labels: AgentHandoffLabels
        let interruptSession: (@MainActor @Sendable (_ sessionID: String) async -> Void)?
        let chooseComputerWorkspaceRoot: (@MainActor @Sendable () async -> String?)?
        let prepared: PreparedBox
        let storeBox: StoreBox

        func quiesce(_ sessionID: String, source: LocalHandoffTarget) async throws {
            guard source == .local else {
                throw Failure(labels.onlyLocalSource)
            }
            let context = try await sessionContext(sessionID, sessions: sessions, workspaces: workspaces, labels: labels)
            if let interruptSession { await interruptSession(sessionID) }

            let status = try await git.status(workspace: context.root)
            guard status.entries.isEmpty else {
                throw Failure(labels.uncommitted(status.entries.count))
            }
            let token = try await github.token(gate: gate)
            do {
                try await git.push(workspace: context.root, token: token)
            } catch {
                throw Failure(labels.notPushed(AgentHandoffBridge.describe(error)))
            }
            guard let head = try await git.log(skip: 0, limit: 1, workspace: context.root).commits.first else {
                throw Failure(labels.noCommits)
            }

            guard let destination = await storeBox.store?.destination else {
                throw Failure(labels.noDestination)
            }
            if try await runtime.isHandoffInFlight(sessionId: sessionID) {
                try await runtime.clearHandoff(sessionId: sessionID)
            }
            try await runtime.beginHandoff(
                sessionId: sessionID, source: source.rawValue, destination: destination.rawValue)
            try await runtime.confirmHandoffQuiesced(
                sessionId: sessionID, source: source.rawValue)

            prepared.set(sessionID, Prepared(
                root: context.root,
                workspaceName: context.workspaceName,
                remoteURL: status.remoteURL,
                headSha: head.sha,
                branch: status.branch,
                packageJson: nil))

            await storeBox.store?.setSummary(
                labels.pushedSummary(status.branch, String(head.sha.prefix(7))))
        }

        func exportPackage(_ sessionID: String) async throws -> Data {
            guard var state = prepared.get(sessionID) else {
                throw Failure(labels.notPrepared)
            }
            let value = try await runtime.exportSessionPackage(
                LocalRuntimeBridge.SessionPackageExportRequest(
                    storageDir: state.root.appendingPathComponent(".coderight/runtime").path,
                    sessionId: sessionID,
                    sinceCursor: nil,
                    workspaceName: state.workspaceName,
                    workspaceIdentityKey: state.remoteURL,
                    sourceTarget: "local",
                    hostLabel: labels.hostLabel,
                    exportedAtMs: UInt64(Date().timeIntervalSince1970 * 1000)))
            let data: Data
            if let text = value as? String {
                data = Data(text.utf8)
            } else if let value, JSONSerialization.isValidJSONObject(value) {
                data = try JSONSerialization.data(withJSONObject: value)
            } else {
                throw Failure(labels.emptyPackage)
            }
            state.packageJson = String(data: data, encoding: .utf8)
            prepared.set(sessionID, state)
            return data
        }

        func resume(_ sessionID: String, destination: LocalHandoffTarget) async throws {
            guard let state = prepared.get(sessionID), let packageJson = state.packageJson else {
                throw Failure(labels.packageMissing)
            }
            let kind: DaemonConfig.TargetKind
            switch destination {
            case .cloud: kind = .cloud
            case .computer: kind = .computer
            case .local: throw Failure(labels.destinationRequired)
            }
            guard let config = await daemonConfig(kind) else { throw Failure(labels.notPaired(labels.targetName(kind))) }
            let messages = try await transcript(sessionID, sessions: sessions, labels: labels)
            let workspaceRoot = try await destinationWorkspaceRoot(kind: kind, config: config, state: state)

            let title = try await sessionContext(sessionID, sessions: sessions, workspaces: workspaces, labels: labels).title
            try await importSession(
                config: config, id: sessionID, title: title,
                workspaceRoot: workspaceRoot, messages: messages,
                source: source, labels: labels)

            _ = try await runtime.resumeHandoffAtDestination(
                sessionId: sessionID, destination: destination.rawValue, packageJson: packageJson)
            try await runtime.clearHandoff(sessionId: sessionID)
        }

        private func destinationWorkspaceRoot(
            kind: DaemonConfig.TargetKind, config: DaemonConfig, state: Prepared
        ) async throws -> String {
            switch kind {
            case .cloud:
                return try await cloudCheckout(config: config, state: state, labels: labels)
            case .computer:
                guard let chooseComputerWorkspaceRoot,
                      let root = await chooseComputerWorkspaceRoot(),
                      !root.trimmingCharacters(in: .whitespaces).isEmpty
                else {
                    throw Failure(labels.chooseFolder(config.label))
                }
                return root.trimmingCharacters(in: .whitespaces)
            }
        }
    }
}
#endif
