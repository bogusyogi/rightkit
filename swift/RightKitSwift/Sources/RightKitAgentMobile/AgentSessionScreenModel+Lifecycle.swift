#if !os(watchOS)
// Start, resume, reconfigure and fork rules of a session screen.
#if os(iOS) || os(macOS)
import Foundation
import RightKitAgentClient
import RightKitCloudProviders
import RightKitFS
import RightKitLLM

extension AgentSessionScreenModel {
    static func describe(_ error: Error) -> String {
        (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
    }

    public func applyCurrentConfiguration(host: AgentSessionScreenHost) async {
        guard !homeVisible, !model.isTurnActive,
              let id = model.currentSessionId, let record = host.sessions.record(id: id),
              let accountID = selectedAccountId, let modelID = selectedModelId else { return }
        let effort = reasoningEffort == "auto" ? nil : reasoningEffort
        guard record.providerAccountId != accountID || record.model != modelID
            || record.permissionMode != permissionMode || record.reasoningEffort != effort else { return }
        host.drafts.save(composer, scope: host.draftScope(id))
        await model.shutDown()
        host.sessions.updateConfiguration(id: id, accountID: accountID, model: modelID,
            permissionMode: permissionMode, reasoningEffort: effort)
        if let updated = host.sessions.record(id: id) { await resume(updated, host: host) }
    }

    public func start(host: AgentSessionScreenHost) async {
        _ = await startSession(host: host)
    }

    @discardableResult
    func supersedeLaunch() -> Int {
        launched = nil
        launchRevision += 1
        return launchRevision
    }

    /// Returns the id of the chat it created.
    func startSession(host: AgentSessionScreenHost) async -> String? {
        let revision = supersedeLaunch()
        if model.currentSessionId != nil { await model.shutDown() }
        guard revision == launchRevision else { return nil }
        startError = nil
        guard let workspace = workspaceForStart(host.workspaces), let selectedModelId else { return nil }
        guard let account = host.providers.accounts.first(where: { $0.id == selectedAccountId }) else { return nil }
        guard await settleTrust(of: workspace, host: host) else { return nil }
        // Another chat may have been opened while the question was up.
        guard revision == launchRevision, model.currentSessionId == nil else { return nil }

        var created: String?
        do {
            let credentials = try await bootstrapCredentials(for: account, host: host)
            guard revision == launchRevision else { return nil }
            let record = host.sessions.create(
                workspaceId: workspace.id,
                providerAccountId: account.id,
                model: selectedModelId,
                permissionMode: permissionMode,
                reasoningEffort: reasoningEffort == "auto" ? nil : reasoningEffort
            )
            created = record.id
            activeWorkspace = workspace
            try await launch(record, model: selectedModelId, account: account, workspace: workspace,
                             credentials: credentials, revision: revision, host: host)
        } catch {
            if revision == launchRevision { startError = Self.describe(error) }
        }
        return created
    }

    private func workspaceForStart(_ workspaces: LocalWorkspaceStore) -> LocalWorkspace? {
        if let selectedWorkspaceId,
           let selected = workspaces.workspaces.first(where: { $0.id == selectedWorkspaceId }) {
            return selected
        }
        let general = workspaces.generalWorkspace(named: labels.generalWorkspaceName, source: labels.generalChatSource)
        if general == nil { startError = workspaces.lastError ?? labels.generalChatUnavailable }
        return general
    }

    public func resume(_ record: AgentSessionRecord<TranscriptMessage, UsageState>, host: AgentSessionScreenHost) async {
        if model.currentSessionId == record.id,
           model.state == .running || (model.state == .ready && holdsRecordedTrust(host)) {
            homeVisible = false
            loadDraft(sessionID: record.id, host: host)
            return
        }
        guard !model.isTurnActive else {
            startError = labels.chatStillRunning
            return
        }
        let revision = supersedeLaunch()
        await model.shutDown()
        guard revision == launchRevision else { return }
        model.showSavedHistory(record)
        loadDraft(sessionID: record.id, host: host)
        homeVisible = false
        startError = nil
        guard let target = resumeTarget(for: record, host: host) else { return }
        let account = target.account
        let workspace = target.workspace
        selectedAccountId = account.id
        selectedWorkspaceId = workspace.id
        selectedModelId = record.model
        permissionMode = AgentPermissionMode.stored(record.permissionMode).rawValue
        reasoningEffort = record.reasoningEffort ?? "auto"
        activeWorkspace = workspace
        guard await settleTrust(of: workspace, host: host) else {
            if revision == launchRevision, model.currentSessionId == record.id { startError = labels.trustUndecided }
            return
        }
        // Another chat may have been opened while the question was up.
        guard revision == launchRevision, model.currentSessionId == record.id else { return }
        do {
            let credentials = try await bootstrapCredentials(for: account, host: host)
            guard revision == launchRevision else { return }
            try await launch(record, model: record.model, account: account, workspace: workspace,
                             credentials: credentials, revision: revision, host: host)
        } catch {
            if revision == launchRevision { startError = Self.describe(error) }
        }
    }

    private func settleTrust(of workspace: LocalWorkspace, host: AgentSessionScreenHost) async -> Bool {
        await trustQuestion.settle(
            workspace, generalChatSource: labels.generalChatSource, decisions: host.workspaceTrust)
    }

    private func holdsRecordedTrust(_ host: AgentSessionScreenHost) -> Bool {
        launched.map { takeRecordedTrust($0, host: host) } ?? true
    }

    /// Brings the open engine to the recorded decision. A grant waits for the next turn, which reopens the
    /// engine with it, so no message on its way is lost. False when a trusted engine had its trust taken
    /// away: it must close now.
    private func takeRecordedTrust(_ launched: AgentLaunchedTrust, host: AgentSessionScreenHost) -> Bool {
        let trusted = LocalWorkspaceTrustStore.trusted
        if AgentSessionTrust.current(for: launched.workspaceID, host.workspaceTrust) == trusted {
            model.nextTurnTrust = model.engineTrust == trusted ? nil : trusted
            return true
        }
        model.nextTurnTrust = nil
        return launched.trust != trusted && model.engineTrust != trusted
    }

    /// A session keeps the trust its engine opened with, so a changed decision reopens the engine: at once
    /// when trust is taken away, stopping the turn in flight, and at the next turn when it is granted.
    public func trustChanged(for workspaceID: String, host: AgentSessionScreenHost) async {
        guard let id = model.currentSessionId else { return }
        if let launched, launched.sessionID == id {
            guard launched.workspaceID == workspaceID, !takeRecordedTrust(launched, host: host) else { return }
            await relaunch(id, host: host)
        } else if activeWorkspace?.id == workspaceID,
                  !model.isTurnActive || !host.workspaceTrust.isTrusted(workspaceID) {
            await relaunch(id, host: host)
        }
    }

    private func relaunch(_ id: String, host: AgentSessionScreenHost) async {
        if !homeVisible { host.drafts.save(composer, scope: host.draftScope(id)) }
        let stoppedTurn = model.isTurnActive
        let revision = supersedeLaunch()
        await model.shutDown()
        guard revision == launchRevision, !homeVisible, let record = host.sessions.record(id: id) else { return }
        await resume(record, host: host)
        if stoppedTurn, model.currentSessionId == id { model.markTurnStopped() }
    }

    private func resumeTarget(
        for record: AgentSessionRecord<TranscriptMessage, UsageState>, host: AgentSessionScreenHost
    ) -> (account: ProviderAccount, workspace: LocalWorkspace)? {
        if record.providerAccountId == labels.removedAccountID {
            startError = labels.removedProvider
            return nil
        }
        guard let account = host.providers.accounts.first(where: { $0.id == record.providerAccountId }) else {
            startError = labels.accountMissing
            return nil
        }
        guard let workspace = host.workspaces.workspaces.first(where: { $0.id == record.workspaceId }) else {
            startError = labels.workspaceMissing
            return nil
        }
        return (account, workspace)
    }

    private typealias Credentials = (
        apiKey: String, tinyFish: String?, githubToken: String?, cloudflare: LocalRuntimeCloudflareConfiguration?
    )

    private func bootstrapCredentials(for account: ProviderAccount, host: AgentSessionScreenHost) async throws -> Credentials {
        let authentication = try await host.providers.sessionAuthentication(for: account, gate: host.lockGate)
        let tinyFish = try await host.webSearch.tinyFishAPIKey(gate: host.lockGate)
        var githubToken: String?
        if host.github.isConnected { githubToken = try await host.github.token(gate: host.lockGate) }
        var cloudflare: LocalRuntimeCloudflareConfiguration?
        if host.cloudflare.isConnected {
            cloudflare = try await host.cloudflare.configuration(gate: host.lockGate)
        }
        return (authentication.runtimeBootstrapCredential, tinyFish, githubToken, cloudflare)
    }

    private func launch(
        _ record: AgentSessionRecord<TranscriptMessage, UsageState>, model modelID: String,
        account: ProviderAccount, workspace: LocalWorkspace, credentials: Credentials, revision: Int,
        host: AgentSessionScreenHost
    ) async throws {
        let root = host.workspaces.url(for: workspace)
        let decisions = host.workspaceTrust
        let sessionID = record.id
        let workspaceID = workspace.id
        // Records what the engine opens with, or answers nil once a newer launch has taken over.
        let trustAtOpen: @MainActor @Sendable () -> String? = { [weak self] in
            guard let self, revision == self.launchRevision else { return nil }
            let trust = AgentSessionTrust.current(for: workspaceID, decisions)
            self.launched = AgentLaunchedTrust(sessionID: sessionID, workspaceID: workspaceID, trust: trust)
            return trust
        }
        try await AgentSessionTrust.open(
            workspace.id, decisions: host.workspaceTrust, isCurrent: { revision == self.launchRevision },
            // A connector that cannot be loaded stops the launch.
            prepare: { try await host.makeConnectors().runtimeConfigurations(gate: host.lockGate) },
            engine: { mcpServers, trust in
                self.launched = AgentLaunchedTrust(sessionID: record.id, workspaceID: workspace.id, trust: trust)
                try await host.launch(AgentSessionLaunch(
                    account: account,
                    model: modelID,
                    apiKey: credentials.apiKey,
                    tinyFishAPIKey: credentials.tinyFish,
                    githubToken: credentials.githubToken,
                    cloudflare: credentials.cloudflare,
                    record: record,
                    workspace: root,
                    workspaceTrust: trust,
                    mcpServers: mcpServers,
                    trustAtOpen: trustAtOpen
                ))
            })
    }

    /// Branches the open conversation from its checkpoint. `opening` runs before the branch is resumed.
    public func fork(
        label: String, keepUserTurns: Int? = nil, followUp: String? = nil,
        host: AgentSessionScreenHost, opening: () -> Void
    ) async {
        guard !model.isTurnActive, !isForking, let parentID = model.currentSessionId,
              let workspace = activeWorkspace else { return }
        isForking = true; startError = nil
        defer { isForking = false }
        await model.checkpointNow()
        guard let parent = host.sessions.record(id: parentID), let checkpoint = parent.checkpointJson else {
            startError = labels.noCheckpoint; return
        }
        do {
            let branch = try await host.runtimeBridge.forkConversation(
                storageDir: host.workspaces.url(for: workspace).appendingPathComponent(labels.runtimeDirectory).path,
                parentSessionId: parent.id, checkpointJson: checkpoint, label: label, keepUserTurns: keepUserTurns)
            guard let id = branch["id"] as? String, let snapshot = branch["checkpointJson"] as? String else {
                throw LocalRuntime.Failure.encoding(labels.forkNotResumable)
            }
            var messages = parent.messages
            if let keepUserTurns {
                let starts = messages.indices.filter { messages[$0].role == .user }
                if keepUserTurns < starts.count { messages = Array(messages.prefix(starts[keepUserTurns])) }
            }
            messages = messages.map { item in
                TranscriptMessage(id: "inherited-\(id)-\(item.id)", role: item.role, text: item.text,
                    toolCallId: item.toolCallId, streaming: false, nonce: item.nonce, diff: item.diff,
                    toolActivity: item.toolActivity, interaction: item.interaction,
                    priorVersions: item.priorVersions, isCompactionBoundary: item.isCompactionBoundary)
            }
            let record = AgentSessionRecord<TranscriptMessage, UsageState>(
                id: id, title: label, workspaceId: parent.workspaceId,
                providerAccountId: parent.providerAccountId, model: parent.model, checkpointJson: snapshot,
                messages: messages, permissionMode: parent.permissionMode, reasoningEffort: parent.reasoningEffort,
                parentSessionId: parent.id)
            host.sessions.restore(record)
            if let error = host.sessions.lastError { throw LocalRuntime.Failure.encoding(error) }
            opening()
            await resume(record, host: host)
            if let followUp, model.state == .ready {
                await model.send(followUp, continuedProcessing: host.continuedProcessing)
            }
        } catch { startError = error.localizedDescription }
    }

    /// Retries the turn holding `message`, or replaces its prompt, on a new branch.
    public func repeatTurn(
        from message: TranscriptMessage, replacing text: String? = nil,
        host: AgentSessionScreenHost, opening: () -> Void
    ) async {
        guard let selected = model.messages.firstIndex(where: { $0.id == message.id }),
              let userIndex = model.messages.indices.prefix(through: selected)
                  .last(where: { model.messages[$0].role == .user }) else { return }
        let priorTurns = model.messages.prefix(userIndex).filter { $0.role == .user }.count
        let prompt = text ?? model.messages[userIndex].text
        await fork(
            label: conversationTitle(host.sessions) + (text == nil ? labels.retrySuffix : labels.editedSuffix),
            keepUserTurns: priorTurns, followUp: prompt, host: host, opening: opening)
    }
}
#endif
#endif
