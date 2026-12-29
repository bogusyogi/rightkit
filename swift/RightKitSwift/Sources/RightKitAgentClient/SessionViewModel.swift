#if !os(watchOS)
import Foundation
import Observation
import RightKitJobQueue
import RightKitStore

/// Words the session model writes into the transcript.
public struct SessionModelLabels: Sendable {
    public var sendFailed = "Message failed to send"
    public var outboxUnavailable = "the outbox is unavailable"
    public var outboxNotSaved = "the outbox could not be saved"
    public var approveToolFailed = "Couldn't approve the tool call"
    public var skipToolFailed = "Couldn't skip the tool call"
    public var answerFailed = "Couldn't send the answer"
    public var approvePlanFailed = "Couldn't approve the plan"
    public var rejectPlanFailed = "Couldn't reject the plan"
    public var interruptFailed = "Couldn't interrupt the run"
    public var steerFailed = "Couldn't send steering guidance"
    public var setModelFailed = "Couldn't switch the model"
    public var runFailed = "Run failed"
    public var runInterrupted = "Run interrupted"
    public var unexpectedResponse = "unexpected daemon response"
    public var connectionFailed = "connection failed"
    public var refusedUnsupported = "this chat cannot take messages from this app"
    public var refused = "the chat refused it"
    public var httpStatus: @Sendable (_ status: Int) -> String = { "daemon returned HTTP \($0)" }
    public var failure: @Sendable (_ title: String, _ detail: String) -> String = {
        "\($0) — \($1). Check the connection and try again."
    }
    public var notDelivered: @Sendable (_ title: String, _ reason: String) -> String = { "\($0) — \($1)." }

    public init() {}
}

/// One remote session: transcript, connection state, outbox and pending interactions.
/// The connection itself runs on iOS only.
@MainActor
@Observable
public final class SessionViewModel {
    public var msgs: [TranscriptMessage] = []
    public var online = false
    public private(set) var connectionState: ConnectionLifecycleState = .idle
    public private(set) var eventCursor = 0
    public var busy = false
    public var turnRunning = false
    public var isTurnActive: Bool { busy || turnRunning }
    public var usage: UsageState = .empty
    public var usageProvider: String?
    public var model: String = ""
    public var models: [String] = []
    public let draftScope: ComposerDraftScope
    public internal(set) var outbox: [OutboxEntry] = []
    public internal(set) var outboxPaused = false

    /// Called after transcript changes with the messages and whether a turn is active.
    @ObservationIgnored public var onTranscriptChange: (@MainActor ([TranscriptMessage], Bool) -> Void)?

    @ObservationIgnored let outboxQueue: JobQueue<OutboxMessage>?
    @ObservationIgnored var outboxDraining = false
    @ObservationIgnored var outboxDrainPending = false
    @ObservationIgnored var outboxStopped = false
    @ObservationIgnored nonisolated(unsafe) var outboxWakeTask: Task<Void, Never>?
    @ObservationIgnored var outboxNow: @Sendable () -> Date = Date.init
    @ObservationIgnored var outboxSleep: @Sendable (TimeInterval) async throws -> Void = { seconds in
        guard seconds > 0 else { return }
        let clamped = min(seconds, TimeInterval(UInt64.max / 1_000_000_000))
        try await Task.sleep(nanoseconds: UInt64((clamped * 1_000_000_000).rounded(.up)))
    }
    @ObservationIgnored var outboxRemoved: Set<String> = []
    @ObservationIgnored let sessionId: String
    @ObservationIgnored let client: any DaemonClienting
    @ObservationIgnored let labels: SessionModelLabels
    @ObservationIgnored let displayLabels: DisplayMessageLabels
    @ObservationIgnored var pendingNonces: Set<String> = []
    @ObservationIgnored nonisolated(unsafe) var lifecycleObservers: [NSObjectProtocol] = []
    #if os(iOS)
    @ObservationIgnored private let lifecycleLabels: SessionLifecycleLabels
    @ObservationIgnored private let backgroundLingerDuration: TimeInterval
    @ObservationIgnored private lazy var lifecycleCoordinator = SessionLifecycleCoordinator<ProtocolEvent>(
        sessionID: sessionId,
        transport: DaemonSessionLifecycleTransport(client: client),
        backgroundLingerDuration: backgroundLingerDuration,
        labels: lifecycleLabels,
        onEvents: { [weak self] events in
            self?.apply(events)
        },
        onStateChange: { [weak self] snapshot in
            self?.applyLifecycleSnapshot(snapshot)
        }
    )
    #endif

    public init(
        sessionId: String,
        daemonID: String,
        client: any DaemonClienting,
        labels: SessionModelLabels = SessionModelLabels(),
        displayLabels: DisplayMessageLabels = DisplayMessageLabels(),
        lifecycleLabels: SessionLifecycleLabels = SessionLifecycleLabels(),
        didBecomeActive: Notification.Name,
        didEnterBackground: Notification.Name,
        outboxQueue: JobQueue<OutboxMessage>?,
        backgroundLingerDuration: TimeInterval = ConnectionBackgroundLinger.maximumDuration
    ) {
        self.sessionId = sessionId
        let scope = ComposerDraftScope(daemonID: daemonID, sessionID: sessionId)
        draftScope = scope
        self.outboxQueue = outboxQueue
        self.client = client
        self.labels = labels
        self.displayLabels = displayLabels
        #if os(iOS)
        self.lifecycleLabels = lifecycleLabels
        self.backgroundLingerDuration = ConnectionBackgroundLinger.boundedDuration(backgroundLingerDuration)
        #endif
        let outboxControls = MessageOutbox.controls(for: scope)
        outboxPaused = outboxControls.paused
        outboxRemoved = outboxControls.removed
        lifecycleObservers = [
            NotificationCenter.default.addObserver(
                forName: didBecomeActive, object: nil, queue: .main
            ) { [weak self] _ in
                Task { @MainActor [weak self] in self?.appDidBecomeActive() }
            },
            NotificationCenter.default.addObserver(
                forName: didEnterBackground, object: nil, queue: .main
            ) { [weak self] _ in
                Task { @MainActor [weak self] in self?.appDidEnterBackground() }
            }
        ]
    }

    deinit {
        outboxWakeTask?.cancel()
        for observer in lifecycleObservers {
            NotificationCenter.default.removeObserver(observer)
        }
    }

    public func start() {
        outboxStopped = false
        syncTranscript()
        Task { [weak self] in await self?.loadModels() }
        Task { [weak self] in await self?.drainOutbox() }
        #if os(iOS)
        lifecycleCoordinator.connect()
        #endif
    }

    public func stop() {
        turnRunning = false
        outboxStopped = true
        cancelOutboxWake()
        #if os(iOS)
        lifecycleCoordinator.stop()
        #endif
    }

    public func reconnect() {
        #if os(iOS)
        lifecycleCoordinator.reconnect()
        #endif
    }

    public func appDidBecomeActive() {
        #if os(iOS)
        lifecycleCoordinator.sessionLifecycleDidBecomeActive()
        #endif
    }

    public func appDidEnterBackground() {
        #if os(iOS)
        lifecycleCoordinator.sessionLifecycleDidEnterBackground()
        #endif
    }

    /// Answers the interaction a surface outside the transcript (for example a Live Activity) was shown.
    public func respond(requestID: String, choice: String) async {
        guard let interaction = msgs.reversed().compactMap(\.interaction).first(where: {
            $0.id == requestID
        }) else { return }
        let approved = choice.caseInsensitiveCompare("Approve") == .orderedSame
            || choice.caseInsensitiveCompare("Allow") == .orderedSame
        switch interaction.kind {
        case .toolApproval:
            await resolveToolApproval(toolCallId: requestID, approved: approved)
        case .plan:
            await resolvePlan(planId: requestID, approved: approved)
        case .question:
            break
        }
    }

    func applyLifecycleSnapshot(_ snapshot: SessionLifecycleSnapshot) {
        eventCursor = max(eventCursor, snapshot.eventCursor)
        switch snapshot.status {
        case .unpaired:
            turnRunning = false
            setConnectionState(.idle)
        case .connecting: setConnectionState(.connecting)
        case .live: setConnectionState(.online)
        case .unauthorized:
            turnRunning = false
            setConnectionState(.unauthorized)
        case let .offline(message): setConnectionState(.offline(message))
        case .cancelled:
            turnRunning = false
            setConnectionState(.cancelled)
        }
    }

    func syncTranscript() {
        onTranscriptChange?(msgs, isTurnActive)
    }

    func loadModels() async {
        guard let settings = try? await client.orchestrationSettings() else { return }
        models = settings.models
        if model.isEmpty, let primary = settings.primaryModel, !primary.isEmpty {
            model = primary
        }
    }

    func advanceEventCursor(to sequence: Int) {
        eventCursor = max(eventCursor, sequence)
    }

    func setConnectionState(_ state: ConnectionLifecycleState) {
        connectionState = state
        online = state.isOnline
        if !state.isOnline {
            cancelOutboxWake()
        } else if outboxQueue != nil, !outboxPaused, !outboxStopped {
            if outboxDraining {
                outboxDrainPending = true
            } else {
                Task { [weak self] in await self?.drainOutbox() }
            }
        }
    }
}
#endif
