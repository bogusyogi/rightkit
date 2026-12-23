#if os(iOS) && canImport(BackgroundTasks)
import BackgroundTasks
import Foundation
import Observation
import os

/// Wording for ``ContinuedProcessingSession``.
public struct ContinuedProcessingSessionLabels: Sendable {
    public var title: String
    public var subtitle: @Sendable (_ model: String) -> String
    public var registrationFailed: String
    public var unavailable: String
    public var expired: String
    public var pausedTitle: String
    public var pausedSubtitle: String
    public var heartbeat: @Sendable (_ minutes: Int) -> String

    public init(
        title: String = "Working",
        subtitle: @escaping @Sendable (String) -> String = { "\($0) is continuing your task" },
        registrationFailed: String = "Background work registration failed. Keep the app open until this finishes.",
        unavailable: String = "Background work is unavailable. Keep the app open until this finishes.",
        expired: String = "Background time ended. Open the app to continue.",
        pausedTitle: String = "Paused",
        pausedSubtitle: String = "Open the app to continue",
        heartbeat: @escaping @Sendable (Int) -> String = { "Still working · \($0) min" }
    ) {
        self.title = title
        self.subtitle = subtitle
        self.registrationFailed = registrationFailed
        self.unavailable = unavailable
        self.expired = expired
        self.pausedTitle = pausedTitle
        self.pausedSubtitle = pausedSubtitle
        self.heartbeat = heartbeat
    }
}

/// Keeps work that the host already runs alive with a continued-processing task: `begin`, `pulse`, `complete`.
/// For work the task itself should run, use ``ContinuedProcessingRunner``.
@available(iOS 26.0, *)
@Observable
@MainActor
public final class ContinuedProcessingSession {

    public private(set) var isActive = false
    public private(set) var statusMessage: String?

    private var task: BGContinuedProcessingTask?
    private var expirationAction: (@MainActor () async -> Void)?
    private var completionPending: Bool?
    private var isExpiring = false
    private var heartbeatTask: Task<Void, Never>?
    private var startedAt: Date?
    private let identifierPrefix: String
    private let labels: ContinuedProcessingSessionLabels

    /// `identifierPrefix` is the permitted identifier without its trailing `.*`.
    public init(identifierPrefix: String, labels: ContinuedProcessingSessionLabels = ContinuedProcessingSessionLabels()) {
        self.identifierPrefix = identifierPrefix
        self.labels = labels
    }

    private func register(identifier: String) -> Bool {
        BGTaskScheduler.shared.register(
            forTaskWithIdentifier: identifier,
            using: .main
        ) { [weak self] task in
            guard let continuedTask = task as? BGContinuedProcessingTask else {
                task.setTaskCompleted(success: false)
                return
            }
            Task { @MainActor [weak self] in
                self?.accept(continuedTask)
            }
        }
    }

    @discardableResult
    public func begin(
        sessionID: String,
        model: String,
        onExpiration: @escaping @MainActor () async -> Void
    ) -> Bool {
        guard !isActive else { return true }

        expirationAction = onExpiration
        completionPending = nil
        let safeSession = sessionID.replacingOccurrences(
            of: "[^A-Za-z0-9-]",
            with: "-",
            options: .regularExpression
        )
        let identifier = "\(identifierPrefix).\(safeSession).\(UUID().uuidString)"
        let request = BGContinuedProcessingTaskRequest(
            identifier: identifier,
            title: labels.title,
            subtitle: labels.subtitle(model)
        )
        request.strategy = .fail

        guard register(identifier: identifier) else {
            expirationAction = nil
            statusMessage = labels.registrationFailed
            return false
        }

        do {
            try BGTaskScheduler.shared.submit(request)
            isActive = true
            statusMessage = nil
            return true
        } catch {
            expirationAction = nil
            isActive = false
            statusMessage = labels.unavailable
            return false
        }
    }

    public func pulse(_ subtitle: String) {
        guard let task else { return }
        if task.progress.totalUnitCount == 0 {
            task.progress.totalUnitCount = 1_000
        }
        task.progress.completedUnitCount = min(950, task.progress.completedUnitCount + 1)
        task.updateTitle(labels.title, subtitle: subtitle)
    }

    public func complete(success: Bool) {
        guard !isExpiring else { return }
        stopHeartbeat()
        let hadActiveRequest = isActive
        isActive = false
        expirationAction = nil
        guard let task else {
            if hadActiveRequest { completionPending = success }
            return
        }
        task.setTaskCompleted(success: success)
        self.task = nil
        completionPending = nil
    }

    public func dismissStatus() {
        statusMessage = nil
    }

    private func accept(_ task: BGContinuedProcessingTask) {
        if let completionPending {
            task.setTaskCompleted(success: completionPending)
            self.completionPending = nil
            return
        }

        self.task = task
        startedAt = Date()
        task.progress.totalUnitCount = 1_000
        task.progress.completedUnitCount = 1
        task.expirationHandler = { @Sendable [weak self] in
            Task { @MainActor [weak self] in
                await self?.expire()
            }
        }
        startHeartbeat()
    }

    private func expire() async {
        guard isActive else { return }
        isExpiring = true
        stopHeartbeat()
        isActive = false
        statusMessage = labels.expired
        task?.updateTitle(labels.pausedTitle, subtitle: labels.pausedSubtitle)
        let action = expirationAction
        expirationAction = nil
        await action?()
        task?.setTaskCompleted(success: false)
        task = nil
        completionPending = nil
        isExpiring = false
    }

    private func startHeartbeat() {
        heartbeatTask?.cancel()
        heartbeatTask = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(15))
                guard !Task.isCancelled, let self, self.isActive else { return }
                let elapsed = Int(Date().timeIntervalSince(self.startedAt ?? Date()))
                self.pulse(self.labels.heartbeat(max(1, elapsed / 60)))
            }
        }
    }

    private func stopHeartbeat() {
        heartbeatTask?.cancel()
        heartbeatTask = nil
        startedAt = nil
    }
}

/// A repeating network-bound `BGProcessingTask` that runs the host's `syncHandler`.
@MainActor
public final class BackgroundProcessingScheduler {
    public let identifier: String
    private let log: Logger

    public var syncHandler: (@Sendable (_ isCancelled: @Sendable () -> Bool) async -> Bool)?

    private var isRegistered = false

    public init(identifier: String, log: Logger) {
        self.identifier = identifier
        self.log = log
    }

    @discardableResult
    public func registerIfNeeded() -> Bool {
        guard !isRegistered else { return true }
        let ok = BGTaskScheduler.shared.register(
            forTaskWithIdentifier: identifier,
            using: .main
        ) { [weak self] task in
            guard let processingTask = task as? BGProcessingTask else {
                task.setTaskCompleted(success: false)
                return
            }
            Task { @MainActor [weak self] in
                await self?.run(processingTask)
            }
        }
        isRegistered = ok
        return ok
    }

    public func scheduleNextSync(earliestIn seconds: TimeInterval = 15 * 60) {
        let request = BGProcessingTaskRequest(identifier: identifier)
        request.earliestBeginDate = Date(timeIntervalSinceNow: seconds)
        request.requiresNetworkConnectivity = true
        request.requiresExternalPower = false
        do {
            try BGTaskScheduler.shared.submit(request)
        } catch {
            log.error("background_sync_submit_failed")
        }
    }

    public func cancelPendingSync() {
        BGTaskScheduler.shared.cancel(taskRequestWithIdentifier: identifier)
    }

    private func run(_ task: BGProcessingTask) async {
        let cancelled = SyncCancellationFlag()
        task.expirationHandler = { @Sendable in
            cancelled.set(true)
        }

        scheduleNextSync()

        guard let syncHandler else {
            task.setTaskCompleted(success: false)
            return
        }

        let madeProgress = await syncHandler { cancelled.get() }
        task.setTaskCompleted(success: madeProgress && !cancelled.get())
    }
}

private final class SyncCancellationFlag: @unchecked Sendable {
    private let lock = NSLock()
    private var value = false

    func set(_ newValue: Bool) {
        lock.lock()
        defer { lock.unlock() }
        value = newValue
    }

    func get() -> Bool {
        lock.lock()
        defer { lock.unlock() }
        return value
    }
}
#endif
