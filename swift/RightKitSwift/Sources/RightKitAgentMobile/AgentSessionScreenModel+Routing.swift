#if !os(watchOS)
// Links, callbacks, model selection and diff walkthrough loading of a session screen.
#if os(iOS) || os(macOS)
import Foundation
import RightKitAgentClient
import RightKitFS
import RightKitGitHub
import RightKitIntents
import RightKitLLM

/// An incoming app link a session screen acts on.
public enum AgentSessionLink: Equatable, Sendable {
    case pairing
    case sessions
    case session
    case newSession
    case project(ref: String)
    case git(ref: String)
    case pullRequests(ref: String)

    public init(_ route: WorkspaceDeepLinkRoute) {
        switch route {
        case .pairing: self = .pairing
        case .sessions: self = .sessions
        case .session: self = .session
        case .newSession: self = .newSession
        case .localProject(let ref): self = .project(ref: ref)
        case .localGit(let ref): self = .git(ref: ref)
        case .localPullRequests(let ref): self = .pullRequests(ref: ref)
        }
    }
}

/// The screen changes a link can ask for.
@MainActor
public struct AgentSessionLinkActions {
    public let clear: () -> Void
    public let reportError: (String) -> Void
    public let showConnectedSessions: () -> Void
    public let pickComputer: () -> Void
    public let returnHome: () -> Void
    public let focusComposer: () -> Void
    public let showSourceControl: (LocalWorkspace) -> Void
    public let showPullRequests: (LocalWorkspace, String) -> Void

    public init(
        clear: @escaping () -> Void,
        reportError: @escaping (String) -> Void,
        showConnectedSessions: @escaping () -> Void,
        pickComputer: @escaping () -> Void,
        returnHome: @escaping () -> Void,
        focusComposer: @escaping () -> Void,
        showSourceControl: @escaping (LocalWorkspace) -> Void,
        showPullRequests: @escaping (LocalWorkspace, String) -> Void
    ) {
        self.clear = clear
        self.reportError = reportError
        self.showConnectedSessions = showConnectedSessions
        self.pickComputer = pickComputer
        self.returnHome = returnHome
        self.focusComposer = focusComposer
        self.showSourceControl = showSourceControl
        self.showPullRequests = showPullRequests
    }
}

extension AgentSessionScreenModel {
    /// Acts on a waiting route. It stays waiting while the connected sessions are on screen.
    public func openPending(
        _ route: WorkspaceDeepLinkRoute?, showingConnectedSessions: Bool, hasPairedComputer: Bool,
        host: AgentSessionScreenHost, actions: AgentSessionLinkActions
    ) {
        guard let route, !showingConnectedSessions else { return }
        open(AgentSessionLink(route), hasPairedComputer: hasPairedComputer, host: host, actions: actions)
    }

    public func open(
        _ link: AgentSessionLink, hasPairedComputer: Bool,
        host: AgentSessionScreenHost, actions: AgentSessionLinkActions
    ) {
        switch link {
        case .pairing:
            actions.clear()
            actions.pickComputer()
        case .sessions:
            if hasPairedComputer {
                actions.showConnectedSessions()
            } else {
                actions.clear()
                actions.pickComputer()
            }
        case .session:
            if hasPairedComputer {
                actions.showConnectedSessions()
            } else {
                actions.clear()
                actions.reportError(labels.pairBeforeSessionLink)
            }
        case .newSession:
            actions.clear()
            actions.returnHome()
            composer = homeDraft
            actions.focusComposer()
        case .project(let ref):
            actions.clear()
            guard let workspace = linkedWorkspace(ref, host: host, actions: actions) else { return }
            actions.returnHome()
            selectedWorkspaceId = workspace.id
            composer = ""
            actions.focusComposer()
        case .git(let ref):
            actions.clear()
            guard let workspace = linkedWorkspace(ref, host: host, actions: actions) else { return }
            actions.showSourceControl(workspace)
        case .pullRequests(let ref):
            actions.clear()
            guard let workspace = linkedWorkspace(ref, host: host, actions: actions) else { return }
            openPullRequests(of: workspace, host: host, actions: actions)
        }
    }

    /// Shows the sessions of a paired computer or cloud target of this kind, or asks to pair one.
    public func openRemote(
        _ kind: DaemonConfig.TargetKind, daemons: [DaemonConfig],
        showSessions: (DaemonConfig) -> Void, pickComputer: (DaemonConfig.TargetKind) -> Void
    ) {
        if let target = daemons.first(where: { $0.targetKind == kind }) {
            showSessions(target)
        } else {
            pickComputer(kind)
        }
    }

    private func linkedWorkspace(
        _ ref: String, host: AgentSessionScreenHost, actions: AgentSessionLinkActions
    ) -> LocalWorkspace? {
        guard let workspace = host.workspaces.workspace(linkedAs: ref, excludingSource: labels.generalChatSource) else {
            actions.reportError(labels.noProject(ref))
            return nil
        }
        return workspace
    }

    private func openPullRequests(
        of workspace: LocalWorkspace, host: AgentSessionScreenHost, actions: AgentSessionLinkActions
    ) {
        Task {
            do {
                let status = try await host.makeGit().status(workspace: host.workspaces.url(for: workspace))
                guard let remote = status.remoteURL,
                      GitHubRepositoryIdentity.parse(remoteURL: remote) != nil else {
                    actions.reportError(labels.noGitHubRemote(workspace.name))
                    return
                }
                actions.showPullRequests(workspace, remote)
            } catch {
                actions.reportError(labels.unreadableProject(workspace.name, error.localizedDescription))
            }
        }
    }

    /// `template` normalizes a command and returns it with the body of the matching template, if any.
    public func perform(
        _ request: CallbackURLRequest, host: AgentSessionScreenHost,
        template: (String) -> (command: String, body: String?),
        startNewSession: () -> Void,
        resumeSession: @MainActor (AgentSessionRecord<TranscriptMessage, UsageState>) async -> Void
    ) async -> Result<Void, CallbackURLController.CallbackURLFailure> {
        switch request.action {
        case .insertPrompt:
            guard let text = request.parameters["text"], !text.isEmpty else {
                return .failure(.init(labels.missingText))
            }
            composer = AgentComposerText.appending(text, to: composer)
            return .success(())
        case .newSession:
            startNewSession()
            return .success(())
        case .openSession:
            guard let id = request.parameters["id"], let record = host.sessions.record(id: id) else {
                return .failure(.init(labels.sessionNotFound(request.parameters["id"] ?? "")))
            }
            await resumeSession(record)
            return .success(())
        case .runPromptTemplate:
            let found = template(request.parameters["command"] ?? "")
            guard let body = found.body else {
                return .failure(.init(labels.noTemplate(found.command)))
            }
            composer = AgentComposerText.appending(body, to: composer)
            return .success(())
        }
    }

    public func loadDiffWalkthrough(host: AgentSessionScreenHost) async {
        guard let activeWorkspace else { return }
        isLoadingDiffWalkthrough = true
        diffWalkthroughError = nil
        diffWalkthroughHunks = []
        defer { isLoadingDiffWalkthrough = false }

        do {
            let diff = try await host.makeGit().diff(workspace: host.workspaces.url(for: activeWorkspace))
            guard let runtime = model.currentRuntime else {
                throw LocalRuntime.Failure.turn(labels.runtimeShutDown)
            }
            diffWalkthroughHunks = try await runtime.diffWalkthrough(diff)
        } catch {
            diffWalkthroughError = error.localizedDescription
        }
    }
}

// Provider and model selection.
extension AgentSessionScreenModel {
    public func selectStartingAccountAndModel(host: AgentSessionScreenHost) {
        let selection = host.routing.startingSelection(
            accountID: selectedAccountId, modelID: selectedModelId, accounts: host.providers.accounts,
            excludedAccountID: labels.removedAccountID)
        selectedAccountId = selection.accountID
        selectedModelId = selection.modelID
    }

    public func chooseProvider(_ account: ProviderAccount, host: AgentSessionScreenHost) {
        selectedAccountId = account.id
        selectedModelId = host.routing.preferredModel(for: account.id)
        availableModels = []
        modelFetchError = nil
        Task { await loadModels(host: host) }
    }

    public func orchestratorChanged(_ reference: ModelReference?, host: AgentSessionScreenHost) {
        guard isLauncherState, let reference,
              host.providers.accounts.contains(where: { $0.id == reference.accountID }) else { return }
        selectedAccountId = reference.accountID
        selectedModelId = reference.modelID
    }

    public func accountsChanged(from old: [ProviderAccount], to new: [ProviderAccount], host: AgentSessionScreenHost) {
        guard let id = selectedAccountId, new.contains(where: { $0.id == id }) else {
            guard isLauncherState else { return }
            selectedAccountId = new.first?.id
            selectedModelId = nil
            availableModels = []
            Task { await loadModels(host: host) }
            return
        }
        guard let previous = old.first(where: { $0.id == id }),
              let current = new.first(where: { $0.id == id }),
              previous.baseURL != current.baseURL else { return }
        selectedModelId = nil
        availableModels = []
        Task { await loadModels(host: host) }
    }

    public func enabledModelsChanged(_ enabled: [String], host: AgentSessionScreenHost) {
        availableModels = enabled
        guard isLauncherState, let accountID = selectedAccountId,
              !host.routing.catalog(for: accountID).isEmpty else { return }
        if !enabled.contains(selectedModelId ?? "") {
            selectedModelId = host.routing.preferredModel(for: accountID) ?? enabled.first
        }
    }

    /// Whether there is a model to choose from, loading the list first. An open chat always loads, as the
    /// list may be another account's, and reports a failure; the launcher shows `modelFetchError` itself.
    public func prepareModelChoice(noModels: String, host: AgentSessionScreenHost) async -> Bool {
        let inChat = !isLauncherState
        if inChat || availableModels.isEmpty { await loadModels(host: host) }
        guard availableModels.isEmpty else { return true }
        if inChat { startError = modelFetchError ?? noModels }
        return false
    }

    public func loadModels(host: AgentSessionScreenHost) async {
        let requestID = UUID()
        modelCatalogRequestID = requestID
        isLoadingModels = false
        let priorSelection = selectedModelId
        availableModels = []
        modelFetchError = nil
        guard let account = host.providers.accounts.first(where: { $0.id == selectedAccountId }) else {
            return
        }

        isLoadingModels = true
        defer { if modelCatalogRequestID == requestID { isLoadingModels = false } }
        do {
            let authentication = try await host.providers.sessionAuthentication(for: account, gate: host.lockGate)
            let ids = try await ProviderModelList.fetch(
                wireProtocol: account.wireProtocol,
                baseURL: account.baseURL,
                apiKey: authentication.runtimeBootstrapCredential
            )
            guard modelCatalogRequestID == requestID,
                  selectedAccountId == account.id,
                  host.providers.accounts.first(where: { $0.id == account.id })?.baseURL == account.baseURL
            else { return }
            host.routing.setCatalog(ids, for: account.id)
            availableModels = host.routing.enabledModels(for: account.id, constrainedTo: ids)
            guard !availableModels.isEmpty else {
                selectedModelId = nil
                modelFetchError = labels.noModelsEnabled(account.label)
                return
            }
            let preferred = host.routing.preferredModel(for: account.id)
            selectedModelId = [priorSelection, preferred, account.model]
                .compactMap { $0 }
                .first(where: { availableModels.contains($0) })
                ?? availableModels.first
        } catch {
            guard modelCatalogRequestID == requestID else { return }
            modelFetchError = Self.describe(error)
        }
    }
}
#endif
#endif
