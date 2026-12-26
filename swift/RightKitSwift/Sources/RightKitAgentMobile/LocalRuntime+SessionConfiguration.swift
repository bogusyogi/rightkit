#if !os(watchOS)
import Foundation
import RightKitAgentClient
import RightKitCloudProviders
import RightKitLLM

extension LocalRuntime.Configuration {
    /// The engine configuration of a saved session: web search only with a TinyFish key, the record's
    /// permission mode and checkpoint, and the spend ceiling stored under `budgetCeilingKey`.
    public static func session(
        record: AgentSessionRecord<TranscriptMessage, UsageState>,
        workspace: URL,
        account: ProviderAccount,
        model: String,
        apiKey: String,
        reasoningEffort: String?,
        mcpServers: [LocalRuntimeMCPConfiguration],
        tinyFishAPIKey: String?,
        githubToken: String?,
        cloudflare: LocalRuntimeCloudflareConfiguration?,
        workspaceTrust: String,
        bundledSkillsDir: String?,
        budgetCeilingKey: String
    ) -> LocalRuntime.Configuration {
        LocalRuntime.Configuration(
            sessionId: record.id,
            workspaceRoot: workspace,
            provider: .init(
                provider: account.wireProtocol.rawValue,
                baseURL: account.baseURL,
                model: model,
                apiKey: apiKey,
                reasoningEffort: reasoningEffort
            ),
            mcpServers: mcpServers,
            webSearch: tinyFishAPIKey.map {
                LocalRuntimeWebSearchConfiguration(provider: "tinyfish", apiKey: $0)
            },
            githubToken: githubToken,
            cloudflare: cloudflare,
            permissionMode: AgentPermissionMode.stored(record.permissionMode).rawValue,
            checkpointJson: record.checkpointJson,
            bundledSkillsDir: bundledSkillsDir,
            budgetCeilingUsd: AgentRunBudget.ceiling(forKey: budgetCeilingKey),
            workspaceTrust: workspaceTrust
        )
    }
}
#endif
