#if !os(watchOS)
import Foundation
import RightKitAgentClient
import RightKitCloudProviders
import RightKitCredentials
import RightKitDiagnostics

/// Moments the host may answer with haptics, analytics or a permission prompt.
public enum AgentConversationSignal: Sendable {
    case sessionStarted
    case messageSent
    case turnCompleted
    case sessionFailed
    case errorShown
    case approvalRequested
}

public enum AgentConversationHaptic: Equatable, Sendable {
    case send, turnCompleted, error, approvalRequested
}

/// What a moment in the conversation asks of the app.
public struct AgentConversationSignalEffects: Equatable, Sendable {
    public var requestsNotificationPermission = false
    /// Recorded once per install.
    public var milestone: FunnelStep?
    public var haptic: AgentConversationHaptic?
}

extension AgentConversationSignal {
    public var effects: AgentConversationSignalEffects {
        switch self {
        case .sessionStarted: return .init(requestsNotificationPermission: true, milestone: .firstSessionStarted)
        case .messageSent: return .init(milestone: .firstMessageSent, haptic: .send)
        case .turnCompleted: return .init(haptic: .turnCompleted)
        case .sessionFailed, .errorShown: return .init(haptic: .error)
        case .approvalRequested: return .init(haptic: .approvalRequested)
        }
    }
}

public enum AgentConversationNotice: Sendable {
    case turnCompleted
    case needsInput
}

/// The words the conversation writes into the transcript or reports; the host supplies them.
public struct AgentConversationLabels: Sendable {
    public var initialModelName: String
    public var untitledChat: String
    public var requestNoLongerWaiting: String
    public var credentialRejected: String
    public var applyingResults: String
    public var noSessionToPin: String
    public var working: @Sendable (_ newEvents: Int) -> String

    public init(
        initialModelName: String,
        untitledChat: String,
        requestNoLongerWaiting: String,
        credentialRejected: String,
        applyingResults: String,
        noSessionToPin: String,
        working: @escaping @Sendable (_ newEvents: Int) -> String
    ) {
        self.initialModelName = initialModelName
        self.untitledChat = untitledChat
        self.requestNoLongerWaiting = requestNoLongerWaiting
        self.credentialRejected = credentialRejected
        self.applyingResults = applyingResults
        self.noSessionToPin = noSessionToPin
        self.working = working
    }
}

/// What the conversation needs from the app that shows it.
public struct AgentConversationHost: Sendable {
    public var labels: AgentConversationLabels
    public var runtimeBridge: LocalRuntimeBridge
    public var signal: @MainActor @Sendable (AgentConversationSignal) -> Void
    public var keepScreenAwake: @MainActor @Sendable (Bool) -> Void
    public var isAppActive: @MainActor @Sendable () -> Bool
    public var notify: @MainActor @Sendable (_ sessionID: String, _ title: String, _ notice: AgentConversationNotice) async -> Void

    public init(
        labels: AgentConversationLabels,
        runtimeBridge: LocalRuntimeBridge,
        signal: @escaping @MainActor @Sendable (AgentConversationSignal) -> Void,
        keepScreenAwake: @escaping @MainActor @Sendable (Bool) -> Void,
        isAppActive: @escaping @MainActor @Sendable () -> Bool,
        notify: @escaping @MainActor @Sendable (String, String, AgentConversationNotice) async -> Void
    ) {
        self.labels = labels
        self.runtimeBridge = runtimeBridge
        self.signal = signal
        self.keepScreenAwake = keepScreenAwake
        self.isAppActive = isAppActive
        self.notify = notify
    }
}

/// A background-work grant that outlives the app leaving the screen.
@MainActor
public protocol AgentContinuedProcessing: AnyObject {
    var isActive: Bool { get }
    @discardableResult
    func begin(sessionID: String, model: String, onExpiration: @escaping @MainActor () async -> Void) -> Bool
    func pulse(_ subtitle: String)
    func complete(success: Bool)
}

/// One session to open: its record, the draft the person had, and how to start its engine.
public struct AgentConversationStart {
    public var record: AgentSessionRecord<TranscriptMessage, UsageState>
    public var store: AgentSessionStore<TranscriptMessage, UsageState>
    public var providerLabel: String
    public var model: String
    public var draft: String
    /// Set when this session cannot run; it becomes the failure shown.
    public var refusal: String?
    public var cloudflareStore: CloudflareAccountStore?
    public var lockGate: AppLockGate?
    public var cloudflareToken: String?
    public var launch: @MainActor (LocalEngineHost) async throws -> LocalRuntime

    /// Not public: only `start(_:settings:...)` builds one, which reads trust as the engine opens.
    init(
        record: AgentSessionRecord<TranscriptMessage, UsageState>,
        store: AgentSessionStore<TranscriptMessage, UsageState>,
        providerLabel: String,
        model: String,
        draft: String,
        refusal: String? = nil,
        cloudflareStore: CloudflareAccountStore? = nil,
        lockGate: AppLockGate? = nil,
        cloudflareToken: String? = nil,
        launch: @escaping @MainActor (LocalEngineHost) async throws -> LocalRuntime
    ) {
        self.record = record
        self.store = store
        self.providerLabel = providerLabel
        self.model = model
        self.draft = draft
        self.refusal = refusal
        self.cloudflareStore = cloudflareStore
        self.lockGate = lockGate
        self.cloudflareToken = cloudflareToken
        self.launch = launch
    }
}

@MainActor
final class AgentCloudflareCredential {
    private var store: CloudflareAccountStore?
    private var lockGate: AppLockGate?
    private var lastAccessToken: String?

    func reset(_ request: AgentConversationStart) {
        store = request.cloudflareStore
        lockGate = request.lockGate
        lastAccessToken = request.cloudflareToken
    }

    func refreshIfNeeded(_ runtime: LocalRuntime) async {
        guard let store, store.isConnected, let lockGate else { return }
        guard let fresh = try? await store.configuration(gate: lockGate) else { return }
        guard fresh.apiToken != lastAccessToken else { return }
        await runtime.updateCloudflareCredential(fresh)
        lastAccessToken = fresh.apiToken
    }
}

extension LocalRuntime {
    public func drainEvents() -> [ProtocolEvent] {
        drainEvents(as: ProtocolEvent.self)
    }
}
#endif
