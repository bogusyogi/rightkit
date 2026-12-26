#if !os(watchOS)
#if os(iOS)
import Foundation
import UIKit

/// Loads history, follows the event stream with retry backoff, and lingers briefly in the background.
public typealias SessionLifecycleStateHandler = @MainActor (SessionLifecycleSnapshot) -> Void

@MainActor
public final class SessionLifecycleCoordinator<Event: SessionLifecycleEvent> {
    public let sessionID: String

    public private(set) var status: SessionLifecycleStatus = .unpaired
    public private(set) var eventCursor = 0

    private let transport: any SessionLifecycleTransport<Event>
    private let onEvents: @MainActor ([Event]) -> Void
    private let labels: SessionLifecycleLabels
    private let onStateChange: SessionLifecycleStateHandler
    private let backgroundLingerDuration: TimeInterval

    private var streamGeneration = 0
    private var streamTask: Task<Void, Never>?
    private var retryDelay: TimeInterval = 0
    private var historyLoaded = false

    private var backgroundTask = UIBackgroundTaskIdentifier.invalid
    private var lingerSleep: Task<Void, Never>?

    public init(
        sessionID: String,
        transport: any SessionLifecycleTransport<Event>,
        backgroundLingerDuration: TimeInterval = SessionLifecycleTiming.backgroundLingerMaximum,
        labels: SessionLifecycleLabels = SessionLifecycleLabels(),
        onEvents: @escaping @MainActor ([Event]) -> Void = { _ in },
        onStateChange: @escaping SessionLifecycleStateHandler = { _ in }
    ) {
        self.sessionID = sessionID
        self.transport = transport
        self.labels = labels
        self.backgroundLingerDuration = SessionLifecycleTiming.boundedBackgroundLinger(
            backgroundLingerDuration
        )
        self.onEvents = onEvents
        self.onStateChange = onStateChange
        emitState()
    }

    deinit {
        lingerSleep?.cancel()
    }

    public var snapshot: SessionLifecycleSnapshot {
        SessionLifecycleSnapshot(
            sessionID: sessionID,
            status: status,
            eventCursor: eventCursor,
            retryDelay: retryDelay,
            streamActive: streamTask != nil,
            backgroundLingerActive: backgroundTask != .invalid || lingerSleep != nil
        )
    }

    public func connect() {
        openConnection(allowUnauthorized: false)
    }

    public func reconnect() {
        cancelStream(incrementGeneration: true)
        endLinger()
        openConnection(allowUnauthorized: true)
    }

    public func refresh() async {
        reconnect()
        let deadline = Date().addingTimeInterval(SessionLifecycleTiming.refreshTimeout)
        while status == .connecting, !Task.isCancelled, Date() < deadline {
            try? await Task.sleep(for: .milliseconds(120))
        }
    }

    public func disconnect() {
        cancelStream(incrementGeneration: true)
        endLinger()
        emitState()
    }

    public func stop() {
        cancelStream(incrementGeneration: true)
        endLinger()
        setStatus(.cancelled)
    }

    public func sessionLifecycleDidBecomeActive() {
        endLinger()
        guard streamTask == nil, status != .unauthorized, status != .cancelled else {
            emitState()
            return
        }
        connect()
    }

    public func sessionLifecycleDidEnterBackground() {
        guard streamTask != nil else { return }
        linger()
    }

    public func scenePhaseDidChange(_ phase: SessionLifecycleScenePhase) {
        switch phase {
        case .active:
            sessionLifecycleDidBecomeActive()
        case .background:
            sessionLifecycleDidEnterBackground()
        case .inactive:
            break
        }
    }

    public func linger() {
        guard streamTask != nil, backgroundTask == .invalid else {
            disconnect()
            return
        }

        lingerSleep?.cancel()
        lingerSleep = nil

        let task = UIApplication.shared.beginBackgroundTask(withName: labels.backgroundTaskName) { [weak self] in
            Task { @MainActor [weak self] in
                self?.expireBackgroundLinger()
            }
        }
        guard task != .invalid else {
            disconnect()
            return
        }

        backgroundTask = task
        let duration = backgroundLingerDuration
        lingerSleep = Task { [weak self] in
            do {
                try await Task.sleep(for: .seconds(duration))
            } catch {
                return
            }
            guard !Task.isCancelled else { return }
            await self?.expireBackgroundLinger()
        }
        emitState()
    }

    public func expireBackgroundLinger(force: Bool = false) {
        guard force || backgroundTask != .invalid || lingerSleep != nil else { return }
        endLinger()
        cancelStream(incrementGeneration: true)
        setStatus(.offline(labels.backgroundExpired))
    }

    public func endLinger() {
        lingerSleep?.cancel()
        lingerSleep = nil
        guard backgroundTask != .invalid else {
            emitState()
            return
        }
        UIApplication.shared.endBackgroundTask(backgroundTask)
        backgroundTask = .invalid
        emitState()
    }

    public func advanceEventCursor(to sequence: Int) {
        eventCursor = max(eventCursor, sequence)
        emitState()
    }

    public func markHistoryLoaded() {
        historyLoaded = true
        emitState()
    }

    public func isStreamActive(_ generation: Int) -> Bool {
        !Task.isCancelled && generation == streamGeneration
    }

    private func openConnection(allowUnauthorized: Bool) {
        guard allowUnauthorized || status != .unauthorized else { return }
        endLinger()
        guard streamTask == nil else {
            emitState()
            return
        }

        retryDelay = 0
        streamGeneration += 1
        let generation = streamGeneration
        setStatus(.connecting)
        streamTask = Task { [weak self] in
            guard let self else { return }
            await self.run(generation: generation)
            await self.finishStream(generation: generation)
        }
        emitState()
    }

    private func cancelStream(incrementGeneration: Bool) {
        streamTask?.cancel()
        streamTask = nil
        if incrementGeneration { streamGeneration += 1 }
        emitState()
    }

    private func finishStream(generation: Int) {
        guard streamGeneration == generation else { return }
        streamTask = nil
        emitState()
    }

    private func accept(_ history: [Event]) {
        let accepted = history.filter { $0.seq > eventCursor }
        guard !accepted.isEmpty else { return }
        onEvents(accepted)
        for event in accepted {
            eventCursor = max(eventCursor, event.seq)
        }
        emitState()
    }

    private func waitForRetry(generation: Int) async -> Bool {
        retryDelay = SessionLifecycleTiming.nextRetryDelay(after: retryDelay)
        emitState()
        do {
            try await Task.sleep(for: .seconds(retryDelay))
        } catch {
            return false
        }
        return isStreamActive(generation)
    }

    private func setStatus(_ next: SessionLifecycleStatus) {
        status = next
        emitState()
    }

    private func emitState() {
        onStateChange(snapshot)
    }
}

extension SessionLifecycleCoordinator {
    private enum HistoryStep {
        case proceed
        case retry
        case stop
    }

    private func run(generation: Int) async {
        while isStreamActive(generation) {
            if !historyLoaded {
                switch await loadHistory(generation: generation) {
                case .proceed:
                    break
                case .retry:
                    continue
                case .stop:
                    return
                }
            }

            guard isStreamActive(generation) else { return }
            guard await streamEvents(generation: generation) else { return }

            guard await waitForRetry(generation: generation) else { return }
        }
    }

    private func loadHistory(generation: Int) async -> HistoryStep {
        do {
            let history = try await transport.eventHistory(session: sessionID)
            guard isStreamActive(generation) else { return .stop }
            accept(history)
            historyLoaded = true
            emitState()
            return .proceed
        } catch {
            guard isStreamActive(generation) else { return .stop }
            if SessionLifecycleFailure.isCancellation(error) { return .stop }
            if SessionLifecycleFailure.isUnauthorized(error) {
                setStatus(.unauthorized)
                return .stop
            }
            setStatus(.offline(SessionLifecycleFailure.message(for: error, labels: labels)))
            guard await waitForRetry(generation: generation) else { return .stop }
            return .retry
        }
    }

    private func streamEvents(generation: Int) async -> Bool {
        setStatus(.connecting)
        do {
            let stream = transport.events(session: sessionID, after: eventCursor)
            for try await event in stream {
                guard isStreamActive(generation) else { return false }
                if event.kind == "streamResyncRequired" {
                    historyLoaded = false
                    setStatus(.offline(labels.restoringHistory))
                    break
                }
                retryDelay = 0

                setStatus(.live)
                guard event.seq > eventCursor else {
                    emitState()
                    continue
                }
                onEvents([event])
                eventCursor = max(eventCursor, event.seq)
                emitState()
            }
            guard isStreamActive(generation) else { return false }
            setStatus(.offline(labels.lostConnection))
        } catch {
            guard isStreamActive(generation) else { return false }
            if SessionLifecycleFailure.isCancellation(error) { return false }
            if SessionLifecycleFailure.isUnauthorized(error) {
                setStatus(.unauthorized)
                return false
            }
            setStatus(.offline(SessionLifecycleFailure.message(for: error, labels: labels)))
        }
        return true
    }
}
#endif
#endif
