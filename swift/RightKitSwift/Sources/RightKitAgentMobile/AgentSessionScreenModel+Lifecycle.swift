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
        if model.currentSessionId != nil { await model.shutDown() }
        startError = nil
        guard let workspace = workspaceForStart(host.workspaces), let selectedModelId else { return }
        guard let account = host.providers.accounts.first(where: { $0.id == selectedAccountId }) else { return }
        guard await settleTrust(of: workspace, host: host) else { return }
        // Another chat may have been opened while the question was up.
        guard model.currentSessionId == nil else { return }

        do {
            let credentials = try await bootstrapCredentials(for: account, host: host)
            let record = host.sessions.create(
                workspaceId: workspace.id,
                providerAccountId: account.id,
                model: selectedModelId,
                permissionMode: permissionMode,
                reasoningEffort: reasoningEffort == "auto" ? nil : reasoningEffort
            )
            activeWorkspace = workspace
            try await launch(record, model: selectedModelId, account: account, workspace: workspace,
                             credentials: credentials, host: host)
        } catch {
            startError = Self.describe(error)
        }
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
        if model.currentSessionId == record.id, model.state == .ready || model.state == .running {
            homeVisible = false
            loadDraft(sessionID: record.id, host: host)
            return
        }
        guard !model.isTurnActive else {
            startError = labels.chatStillRunning
            return
        }
        await model.shutDown()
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
            if model.currentSessionId == record.id { startError = labels.trustUndecided }
            return
        }
        // Another chat may have been opened while the question was up.
        guard model.currentSessionId == record.id else { return }
        do {
            let credentials = try await bootstrapCredentials(for: account, host: host)
            try await launch(record, model: record.model, account: account, workspace: workspace,
                             credentials: credentials, host: host)
        } catch {
            startError = Self.describe(error)
        }
    }

    private func settleTrust(of workspace: LocalWorkspace, host: AgentSessionScreenHost) async -> Bool {
        await trustQuestion.settle(
            workspace, generalChatSource: labels.generalChatSource, decisions: host.workspaceTrust)
    }

    /// A session keeps the trust it started with, so a changed decision for its project starts it again.
    /// Granting trust waits for a running turn; taking it away does not.
    public func trustChanged(for workspaceID: String, host: AgentSessionScreenHost) async {
        guard activeWorkspace?.id == workspaceID, let id = model.currentSessionId,
              !model.isTurnActive || !host.workspaceTrust.isTrusted(workspaceID) else { return }
        if !homeVisible { host.drafts.save(composer, scope: host.draftScope(id)) }
        await model.shutDown()
        guard !homeVisible, let record = host.sessions.record(id: id) else { return }
        await resume(record, host: host)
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
        account: ProviderAccount, workspace: LocalWorkspace, credentials: Credentials, host: AgentSessionScreenHost
    ) async throws {
        let root = host.workspaces.url(for: workspace)
        let trust = host.workspaceTrust.decision(for: workspace.id) ?? LocalWorkspaceTrustStore.untrusted
        // A connector that cannot be loaded stops the launch.
        let mcpServers = try await host.makeConnectors().runtimeConfigurations(gate: host.lockGate)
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
            mcpServers: mcpServers
        ))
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
