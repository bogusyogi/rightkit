#if !os(watchOS)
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

extension AgentSessionLaunch {
    /// The engine configuration of this launch, with the reasoning effort its record holds.
    func engineConfiguration(bundledSkillsDir: String?, budgetCeilingKey: String) -> LocalRuntime.Configuration {
        .session(
            record: record,
            workspace: workspace,
            account: account,
            model: model,
            apiKey: apiKey,
            reasoningEffort: record.reasoningEffort,
            mcpServers: mcpServers,
            tinyFishAPIKey: tinyFishAPIKey,
            githubToken: githubToken,
            cloudflare: cloudflare,
            workspaceTrust: workspaceTrust,
            bundledSkillsDir: bundledSkillsDir,
            budgetCeilingKey: budgetCeilingKey
        )
    }

    /// The conversation this launch opens: its saved draft, and a refusal when it names a removed account or
    /// model. `launch` opens the engine.
    @MainActor
    func conversationStart(
        removedAccountID: String,
        removedModelID: String,
        removedMessage: String,
        sessions: AgentSessionStore<TranscriptMessage, UsageState>,
        drafts: ComposerDraftStore,
        draftScope: (String) -> ComposerDraftScope,
        cloudflare store: CloudflareAccountStore?,
        lockGate: AppLockGate?,
        launch: @escaping @MainActor (LocalEngineHost) async throws -> LocalRuntime
    ) -> AgentConversationStart {
        AgentConversationStart(
            record: record,
            store: sessions,
            providerLabel: account.label,
            model: model,
            draft: drafts.load(scope: draftScope(record.id)),
            refusal: account.refusal(
                model: model,
                removedAccountID: removedAccountID,
                removedModelID: removedModelID,
                message: removedMessage),
            cloudflareStore: store,
            lockGate: lockGate,
            cloudflareToken: cloudflare?.apiToken,
            launch: launch
        )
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
        var launch = launch
        if let trustAtOpen = launch.trustAtOpen {
            guard let trust = trustAtOpen() else { return }
            launch.workspaceTrust = trust
        }
        let opening = launch
        await start(opening.conversationStart(
            removedAccountID: settings.removedAccountID,
            removedModelID: settings.removedModelID,
            removedMessage: settings.removedMessage,
            sessions: sessions,
            drafts: drafts,
            draftScope: draftScope,
            cloudflare: cloudflare,
            lockGate: lockGate,
            launch: { host in
                try await host.launch(
                    configuration: opening.engineConfiguration(
                        bundledSkillsDir: settings.bundledSkillsDir,
                        budgetCeilingKey: settings.budgetCeilingKey),
                    engine: settings.engine
                )
            }
        ))
    }
}

@MainActor
enum AgentOrchestratorChoice {
    /// The choice reaches the open chat only when the routing store accepts it.
    static func choose(
        _ modelID: String, accountID: String?, removedAccountID: String,
        routing: any AgentModelRouting, apply: () async -> Void
    ) async {
        guard routing.chooseOrchestrator(accountID: accountID, modelID: modelID, excluding: removedAccountID)
        else { return }
        await apply()
    }
}

extension AgentSessionScreenModel {
    /// Makes `modelID` of the selected account the orchestrator and applies it to the open chat.
    public func chooseOrchestrator(_ modelID: String, host: AgentSessionScreenHost) async {
        await AgentOrchestratorChoice.choose(
            modelID, accountID: selectedAccountId, removedAccountID: labels.removedAccountID, routing: host.routing
        ) { await applyCurrentConfiguration(host: host) }
    }
}
#endif
#endif
