// Turns a launched session into an open conversation with a running engine.
#if os(iOS) || os(macOS)
import Foundation
import RightKitAgentClient
import RightKitCloudProviders
import RightKitCredentials
import RightKitLLM
import RightKitStore

/// What every session on this device starts with. The host supplies all of it once.
public struct AgentSessionEngineSettings: Sendable {
    public var engine: LocalAgentEngine
    public var bundledSkillsDir: String?
    /// The `UserDefaults` key of the per-run spend ceiling.
    public var budgetCeilingKey: String
    public var removedAccountID: String
    public var removedModelID: String
    /// Shown when a session still names the removed account or model.
    public var removedMessage: String

    public init(
        engine: LocalAgentEngine,
        bundledSkillsDir: String?,
        budgetCeilingKey: String,
        removedAccountID: String,
        removedModelID: String,
        removedMessage: String
    ) {
        self.engine = engine
        self.bundledSkillsDir = bundledSkillsDir
        self.budgetCeilingKey = budgetCeilingKey
        self.removedAccountID = removedAccountID
        self.removedModelID = removedModelID
        self.removedMessage = removedMessage
    }
}

extension AgentConversationModel {
    /// Opens `launch` with its saved draft. The engine configuration is read when the engine starts.
    public func start(
        _ launch: AgentSessionLaunch,
        settings: AgentSessionEngineSettings,
        sessions: AgentSessionStore<TranscriptMessage, UsageState>,
        drafts: ComposerDraftStore,
        draftScope: (String) -> ComposerDraftScope,
        cloudflare: CloudflareAccountStore?,
        lockGate: AppLockGate?
    ) async {
        await start(AgentConversationStart(
            record: launch.record,
            store: sessions,
            providerLabel: launch.account.label,
            model: launch.model,
            draft: drafts.load(scope: draftScope(launch.record.id)),
            refusal: launch.account.refusal(
                model: launch.model,
                removedAccountID: settings.removedAccountID,
                removedModelID: settings.removedModelID,
                message: settings.removedMessage),
            cloudflareStore: cloudflare,
            lockGate: lockGate,
            cloudflareToken: launch.cloudflare?.apiToken,
            launch: { host in
                try await host.launch(
                    configuration: .session(
                        record: launch.record,
                        workspace: launch.workspace,
                        account: launch.account,
                        model: launch.model,
                        apiKey: launch.apiKey,
                        reasoningEffort: launch.record.reasoningEffort,
                        mcpServers: launch.mcpServers,
                        tinyFishAPIKey: launch.tinyFishAPIKey,
                        githubToken: launch.githubToken,
                        cloudflare: launch.cloudflare,
                        workspaceTrust: launch.workspaceTrust,
                        bundledSkillsDir: settings.bundledSkillsDir,
                        budgetCeilingKey: settings.budgetCeilingKey
                    ),
                    engine: settings.engine
                )
            }
        ))
    }
}

extension AgentSessionScreenModel {
    /// Makes `modelID` of the selected account the orchestrator and applies it to the open chat.
    public func chooseOrchestrator(_ modelID: String, host: AgentSessionScreenHost) async {
        guard host.routing.chooseOrchestrator(
            accountID: selectedAccountId, modelID: modelID, excluding: labels.removedAccountID
        ) else { return }
        await applyCurrentConfiguration(host: host)
    }
}
#endif
