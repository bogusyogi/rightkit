#if !os(watchOS)
// What a session screen's model needs from its host: stores, engine functions and wording.
#if os(iOS) || os(macOS)
import Foundation
import RightKitAgentClient
import RightKitCloudProviders
import RightKitCredentials
import RightKitFS
import RightKitGitHub
import RightKitLLM
import RightKitStore

/// The part of a model routing store a session screen reads and writes.
@MainActor
public protocol AgentModelRouting: AnyObject {
    func startingSelection(
        accountID: String?, modelID: String?, accounts: [ProviderAccount], excludedAccountID: String
    ) -> (accountID: String?, modelID: String?)
    func preferredModel(for accountID: String) -> String?
    func chooseOrchestrator(accountID: String?, modelID: String, excluding excluded: String) -> Bool
    func catalog(for accountID: String) -> [String]
    func setCatalog(_ modelIDs: [String], for accountID: String)
    func enabledModels(for accountID: String, constrainedTo modelIDs: [String]?) -> [String]
}

extension RoleModelRoutingStore: AgentModelRouting {}

/// Everything needed to open an engine for one record.
public struct AgentSessionLaunch: Sendable {
    public let account: ProviderAccount
    public let model: String
    public let apiKey: String
    public let tinyFishAPIKey: String?
    public let githubToken: String?
    public let cloudflare: LocalRuntimeCloudflareConfiguration?
    public let record: AgentSessionRecord<TranscriptMessage, UsageState>
    public let workspace: URL
    public internal(set) var workspaceTrust: String
    /// The enabled MCP connectors, with their credentials.
    public let mcpServers: [LocalRuntimeMCPConfiguration]
    /// Read as the engine is about to open, since the host may have waited: the trust to open with, or nil
    /// when a newer launch has taken over.
    var trustAtOpen: (@MainActor @Sendable () -> String?)? = nil
}

@MainActor
public struct AgentSessionScreenHost {
    public let providers: ProviderAccountStore
    public let routing: any AgentModelRouting
    public let webSearch: WebSearchCredentialStore
    public let workspaces: LocalWorkspaceStore
    public let sessions: AgentSessionStore<TranscriptMessage, UsageState>
    public let lockGate: AppLockGate
    public let github: GitHubAccountStore
    public let cloudflare: CloudflareAccountStore
    public let workspaceTrust: LocalWorkspaceTrustStore
    public let drafts: ComposerDraftStore
    public let draftScope: (String) -> ComposerDraftScope
    public let continuedProcessing: (any AgentContinuedProcessing)?
    public let runtimeBridge: LocalRuntimeBridge
    public let makeGit: () -> LocalGitService
    public let makeConnectors: @MainActor () -> LocalMCPConnectorStore
    public let launch: @MainActor (AgentSessionLaunch) async throws -> Void
    /// Stops the microphone and anything being read aloud.
    public let stopVoice: @MainActor () -> Void

    public init(
        providers: ProviderAccountStore,
        routing: any AgentModelRouting,
        webSearch: WebSearchCredentialStore,
        workspaces: LocalWorkspaceStore,
        sessions: AgentSessionStore<TranscriptMessage, UsageState>,
        lockGate: AppLockGate,
        github: GitHubAccountStore,
        cloudflare: CloudflareAccountStore,
        workspaceTrust: LocalWorkspaceTrustStore,
        drafts: ComposerDraftStore,
        draftScope: @escaping (String) -> ComposerDraftScope,
        continuedProcessing: (any AgentContinuedProcessing)?,
        runtimeBridge: LocalRuntimeBridge,
        makeGit: @escaping () -> LocalGitService,
        makeConnectors: @escaping @MainActor () -> LocalMCPConnectorStore,
        launch: @escaping @MainActor (AgentSessionLaunch) async throws -> Void,
        stopVoice: @escaping @MainActor () -> Void
    ) {
        self.providers = providers
        self.routing = routing
        self.webSearch = webSearch
        self.workspaces = workspaces
        self.sessions = sessions
        self.lockGate = lockGate
        self.github = github
        self.cloudflare = cloudflare
        self.workspaceTrust = workspaceTrust
        self.drafts = drafts
        self.draftScope = draftScope
        self.continuedProcessing = continuedProcessing
        self.runtimeBridge = runtimeBridge
        self.makeGit = makeGit
        self.makeConnectors = makeConnectors
        self.launch = launch
        self.stopVoice = stopVoice
    }
}

/// The host's names and words.
public struct AgentSessionScreenLabels: Sendable {
    public var removedAccountID: String
    public var generalWorkspaceName: String
    public var generalChatSource: String
    public var generalChatTitle: String
    public var runtimeDirectory: String
    public var attachmentsDirectory: String
    public var attachmentsHeading: String
    public var tooManyAttachments: String
    public var speakRepliesKeyPrefix: String
    public var removedProvider: String
    public var chatStillRunning: String
    public var accountMissing: String
    public var workspaceMissing: String
    public var trustUndecided: String
    public var generalChatUnavailable: String
    public var noCheckpoint: String
    public var forkNotResumable: String
    public var retrySuffix: String
    public var editedSuffix: String
    public var pairBeforeSessionLink: String
    public var runtimeShutDown: String
    public var missingText: String
    public var attachFailed: @Sendable (String) -> String
    public var exportFailed: @Sendable (String) -> String
    public var noModelsEnabled: @Sendable (String) -> String
    public var noProject: @Sendable (String) -> String
    public var noGitHubRemote: @Sendable (String) -> String
    public var unreadableProject: @Sendable (String, String) -> String
    public var sessionNotFound: @Sendable (String) -> String
    public var noTemplate: @Sendable (String) -> String

    public init(
        removedAccountID: String,
        generalWorkspaceName: String,
        generalChatSource: String,
        generalChatTitle: String,
        runtimeDirectory: String,
        attachmentsDirectory: String,
        attachmentsHeading: String,
        tooManyAttachments: String,
        speakRepliesKeyPrefix: String,
        removedProvider: String,
        chatStillRunning: String,
        accountMissing: String,
        workspaceMissing: String,
        trustUndecided: String,
        generalChatUnavailable: String,
        noCheckpoint: String,
        forkNotResumable: String,
        retrySuffix: String,
        editedSuffix: String,
        pairBeforeSessionLink: String,
        runtimeShutDown: String,
        missingText: String,
        attachFailed: @escaping @Sendable (String) -> String,
        exportFailed: @escaping @Sendable (String) -> String,
        noModelsEnabled: @escaping @Sendable (String) -> String,
        noProject: @escaping @Sendable (String) -> String,
        noGitHubRemote: @escaping @Sendable (String) -> String,
        unreadableProject: @escaping @Sendable (String, String) -> String,
        sessionNotFound: @escaping @Sendable (String) -> String,
        noTemplate: @escaping @Sendable (String) -> String
    ) {
        self.removedAccountID = removedAccountID
        self.generalWorkspaceName = generalWorkspaceName
        self.generalChatSource = generalChatSource
        self.generalChatTitle = generalChatTitle
        self.runtimeDirectory = runtimeDirectory
        self.attachmentsDirectory = attachmentsDirectory
        self.attachmentsHeading = attachmentsHeading
        self.tooManyAttachments = tooManyAttachments
        self.speakRepliesKeyPrefix = speakRepliesKeyPrefix
        self.removedProvider = removedProvider
        self.chatStillRunning = chatStillRunning
        self.accountMissing = accountMissing
        self.workspaceMissing = workspaceMissing
        self.trustUndecided = trustUndecided
        self.generalChatUnavailable = generalChatUnavailable
        self.noCheckpoint = noCheckpoint
        self.forkNotResumable = forkNotResumable
        self.retrySuffix = retrySuffix
        self.editedSuffix = editedSuffix
        self.pairBeforeSessionLink = pairBeforeSessionLink
        self.runtimeShutDown = runtimeShutDown
        self.missingText = missingText
        self.attachFailed = attachFailed
        self.exportFailed = exportFailed
        self.noModelsEnabled = noModelsEnabled
        self.noProject = noProject
        self.noGitHubRemote = noGitHubRemote
        self.unreadableProject = unreadableProject
        self.sessionNotFound = sessionNotFound
        self.noTemplate = noTemplate
    }
}
#endif
#endif
