import Foundation
#if os(iOS) && canImport(BackgroundTasks)
@preconcurrency import BackgroundTasks
#endif

public struct ContinuedProcessingConfiguration: Sendable {
    /// The wildcard entry the host declares in `BGTaskSchedulerPermittedIdentifiers`.
    public var permittedIdentifier: String
    /// The concrete identifier registered and submitted.
    public var identifier: String
    public var title: String
    public var subtitle: String

    public init(permittedIdentifier: String, identifier: String, title: String, subtitle: String) {
        self.permittedIdentifier = permittedIdentifier
        self.identifier = identifier
        self.title = title
        self.subtitle = subtitle
    }
}

/// Runs one piece of finishing work (such as a final transcription) as an iOS 26 continued
/// processing task, so it survives the app leaving the foreground. Anything that rules that out
/// returns `.unavailable` and the caller runs the work itself.
@MainActor
public final class ContinuedProcessingRunner<Outcome: Sendable> {
    public enum PerformanceResult {
        case unavailable
        case completed(Outcome)
        case aborted
    }

    private let configuration: ContinuedProcessingConfiguration
    private let isAppActive: @MainActor () -> Bool
    private let succeeded: @MainActor (Outcome) -> Bool
    private let trace: @Sendable (String, [String: Any]) -> Void

    private var registeredIdentifiers = Set<String>()
    private var pendingWork: (@MainActor @Sendable () async -> Outcome)?
    private var pendingResult: CheckedContinuation<Outcome?, Never>?
    private var requestIdentifier: String?
    private var requestToken: UUID?
    private var workerTask: Task<Outcome, Never>?
    private var workerRequestIdentifier: String?
    private var workerRequestToken: UUID?
    private var activeTaskIdentity: ObjectIdentifier?
    private var abortedRequestTokens = Set<UUID>()

    public init(configuration: ContinuedProcessingConfiguration,
                isAppActive: @escaping @MainActor () -> Bool,
                succeeded: @escaping @MainActor (Outcome) -> Bool,
                trace: @escaping @Sendable (String, [String: Any]) -> Void) {
        self.configuration = configuration
        self.isAppActive = isAppActive
        self.succeeded = succeeded
        self.trace = trace
    }

#if os(iOS) && canImport(BackgroundTasks)
    @available(iOS 26.0, *)
    private func register(identifier: String, source: String) -> Bool {
        guard !registeredIdentifiers.contains(identifier) else { return true }
        let trace = self.trace
        let didRegister = BGTaskScheduler.shared.register(
            forTaskWithIdentifier: identifier,
            using: nil
        ) { @Sendable [weak self] task in
            guard let task = task as? BGContinuedProcessingTask else {
                trace("continued_processing_handler_type_failed", [
                    "identifier": identifier,
                    "task_type": String(reflecting: type(of: task)),
                ])
                task.setTaskCompleted(success: false)
                return
            }
            nonisolated(unsafe) let launched = task
            Task { @MainActor [weak self] in
                guard let self else {
                    launched.setTaskCompleted(success: false)
                    return
                }
                await self.run(task: launched)
            }
        }
        guard didRegister else {
            trace("continued_processing_register_failed", [
                "identifier": identifier,
                "source": source,
                "bundle_identifier": Bundle.main.bundleIdentifier ?? "unknown",
                "fallback": "bounded_background_task",
            ])
            return false
        }
        registeredIdentifiers.insert(identifier)
        trace("continued_processing_registered", [
            "identifier": identifier,
            "source": source,
            "bundle_identifier": Bundle.main.bundleIdentifier ?? "unknown",
        ])
        return true
    }
#endif

    public func performIfEligible(
        _ work: @escaping @MainActor @Sendable () async -> Outcome
    ) async -> PerformanceResult {
#if os(iOS) && canImport(BackgroundTasks)
        guard #available(iOS 26.0, *),
              isAppActive(),
              pendingWork == nil else { return .unavailable }
        let identifier = configuration.identifier
        guard register(identifier: identifier, source: "lazy_stop") else { return .unavailable }
        pendingWork = work
        requestIdentifier = identifier
        let token = UUID()
        requestToken = token
        let result = await withTaskCancellationHandler {
            await withCheckedContinuation { (continuation: CheckedContinuation<Outcome?, Never>) in
                pendingResult = continuation
                Task { @MainActor [weak self] in
                    guard let self else { return }
                    let request = BGContinuedProcessingTaskRequest(
                        identifier: identifier,
                        title: self.configuration.title,
                        subtitle: self.configuration.subtitle
                    )
                    request.strategy = .fail
                    do {
                        var osPath = "legacy"
                        #if compiler(>=6.4)
                        if #available(iOS 27.0, *) {
                            try await BGTaskScheduler.shared.submitTaskRequest(request)
                            osPath = "async"
                        } else {
                            try BGTaskScheduler.shared.submit(request)
                        }
                        #else
                        try BGTaskScheduler.shared.submit(request)
                        #endif
                        self.trace("continued_processing_submitted", [
                            "identifier": identifier,
                            "os_path": osPath
                        ])
                    } catch {
                        self.trace("continued_processing_submit_failed", [
                            "identifier": identifier,
                            "error_domain": (error as NSError).domain,
                            "error_code": (error as NSError).code,
                            "fallback": "bounded_background_task",
                        ])
                        self.resolve(nil, requestIdentifier: identifier, requestToken: token)
                    }
                }
            }
        } onCancel: {
            Task { @MainActor [weak self] in
                self?.resolve(
                    nil,
                    aborted: true,
                    requestIdentifier: identifier,
                    requestToken: token
                )
            }
        }
        if abortedRequestTokens.remove(token) != nil {
            return .aborted
        }
        guard let result else { return .unavailable }
        return .completed(result)
#else
        return .unavailable
#endif
    }

#if os(iOS) && canImport(BackgroundTasks)
    @available(iOS 26.0, *)
    private func run(task: BGContinuedProcessingTask) async {
        let identifier = task.identifier
        let taskIdentity = ObjectIdentifier(task)
        guard let token = requestToken else {
            task.setTaskCompleted(success: false)
            return
        }
        guard let work = pendingWork else {
            trace("continued_processing_handler_missing_work", [
                "identifier": identifier,
            ])
            task.setTaskCompleted(success: false)
            return
        }
        let expiring = ExpiringTask(task)
        task.expirationHandler = { @Sendable [weak self] in
            Task { @MainActor [weak self] in
                guard let self else { return }
                self.trace("continued_processing_expired", [
                    "identifier": expiring.task?.identifier ?? "unknown",
                ])
                self.resolve(
                    nil,
                    aborted: true,
                    requestIdentifier: identifier,
                    requestToken: token,
                    taskIdentity: taskIdentity
                )
                expiring.task?.setTaskCompleted(success: false)
            }
        }
        task.progress.totalUnitCount = 100
        task.progress.completedUnitCount = 5
        let worker = Task { @MainActor in await work() }
        workerTask = worker
        workerRequestIdentifier = identifier
        workerRequestToken = token
        activeTaskIdentity = taskIdentity
        let outcome = await worker.value
        guard workerRequestIdentifier == identifier,
              workerRequestToken == token,
              activeTaskIdentity == taskIdentity else {
            task.setTaskCompleted(success: false)
            return
        }
        workerTask = nil
        workerRequestIdentifier = nil
        if abortedRequestTokens.contains(token) {
            task.setTaskCompleted(success: false)
            return
        }
        task.progress.completedUnitCount = 100
        resolve(
            outcome,
            requestIdentifier: identifier,
            requestToken: token,
            taskIdentity: taskIdentity
        )
        let success = succeeded(outcome)
        trace("continued_processing_completed", [
            "identifier": identifier,
            "success": success,
        ])
        task.setTaskCompleted(success: success)
    }
#endif

    private func resolve(
        _ outcome: Outcome?,
        aborted: Bool = false,
        requestIdentifier expectedRequestIdentifier: String? = nil,
        requestToken expectedRequestToken: UUID? = nil,
        taskIdentity expectedTaskIdentity: ObjectIdentifier? = nil
    ) {
        guard expectedRequestIdentifier == nil || expectedRequestIdentifier == requestIdentifier else { return }
        guard expectedRequestToken == nil || expectedRequestToken == requestToken else { return }
        guard expectedTaskIdentity == nil || expectedTaskIdentity == activeTaskIdentity else { return }
        if aborted, let requestToken {
            abortedRequestTokens.insert(requestToken)
        }
        workerTask?.cancel()
        workerTask = nil
        workerRequestIdentifier = nil
        workerRequestToken = nil
        activeTaskIdentity = nil
        let continuation = pendingResult
        pendingResult = nil
        pendingWork = nil
        if let requestIdentifier {
#if os(iOS) && canImport(BackgroundTasks)
            if #available(iOS 26.0, *) {
                BGTaskScheduler.shared.cancel(taskRequestWithIdentifier: requestIdentifier)
            }
#endif
        }
        self.requestIdentifier = nil
        self.requestToken = nil
        continuation?.resume(returning: outcome)
    }
}

#if os(iOS) && canImport(BackgroundTasks)
/// Lets the expiration handler, which runs off the main actor, name its task without retaining it.
@MainActor
private final class ExpiringTask {
    weak var task: BGTask?

    init(_ task: BGTask) {
        self.task = task
    }
}
#endif
