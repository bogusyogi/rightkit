import Foundation

/// Holds one host background task across work that must finish after the app leaves the screen.
/// Nested and overlapping work shares the running task, which ends with the last of it; expiry ends it once. The host supplies the platform calls,
/// which keeps this usable where `UIApplication` is unavailable.
public final class BackgroundTaskKeeper: @unchecked Sendable {
    public typealias Expiration = @Sendable () -> Void

    private let begin: @Sendable (_ name: String, _ expiration: @escaping Expiration) -> Int
    private let end: @Sendable (_ identifier: Int) -> Void
    private let invalidIdentifier: Int
    private let logName: String
    private let lock = NSLock()
    private var activeTaskID: Int
    private var activeReason = ""
    /// How many callers use the active task.
    private var activeUses = 0

    public init(
        invalidIdentifier: Int,
        logName: String = "BackgroundTaskKeeper",
        begin: @escaping @Sendable (_ name: String, _ expiration: @escaping Expiration) -> Int,
        end: @escaping @Sendable (_ identifier: Int) -> Void
    ) {
        self.invalidIdentifier = invalidIdentifier
        self.logName = logName
        self.begin = begin
        self.end = end
        activeTaskID = invalidIdentifier
    }

    /// A keeper with its own task, so it neither reuses nor ends this one's.
    public func independent() -> BackgroundTaskKeeper {
        BackgroundTaskKeeper(
            invalidIdentifier: invalidIdentifier, logName: logName, begin: begin, end: end)
    }

    public func withBackgroundTask<T>(name: String, _ work: @escaping @Sendable () async -> T) async -> T {
        let taskID = beginBackgroundTask(named: name)
        defer { endBackgroundTask(taskID) }
        return await work()
    }

    public func withIndependentBackgroundTask<T>(name: String, _ work: @escaping @Sendable () async -> T) async -> T {
        await independent().withBackgroundTask(name: name, work)
    }

    @MainActor
    public func startIndependentBackgroundTask(name: String, _ work: @escaping @MainActor @Sendable () async -> Void) {
        let keeper = independent()
        let taskID = keeper.beginBackgroundTask(named: name)
        Task { @MainActor in
            defer { keeper.endBackgroundTask(taskID) }
            await work()
        }
    }

    /// Begins the named task and returns the call that ends it, for work that outlives one scope.
    public func assertion(named name: String) -> @Sendable () -> Void {
        let identifier = beginBackgroundTask(named: name)
        return { self.endBackgroundTask(identifier) }
    }

    /// Balance each call with one `endBackgroundTask`.
    public func beginBackgroundTask(named name: String) -> Int {
        lock.lock()
        let identifier = activeTaskID
        if identifier == invalidIdentifier {
            let id = begin(name) { [weak self] in
                self?.endActiveTask(reason: "expiration-handler")
            }
            activeTaskID = id
            activeReason = name
            activeUses = 1
            lock.unlock()
            return id
        }
        activeUses += 1
        lock.unlock()
        return identifier
    }

    public func endBackgroundTask(_ identifier: Int) {
        lock.lock()
        guard activeTaskID == identifier, identifier != invalidIdentifier else {
            lock.unlock()
            return
        }
        activeUses -= 1
        guard activeUses == 0 else {
            lock.unlock()
            return
        }
        activeTaskID = invalidIdentifier
        activeReason = ""
        lock.unlock()
        end(identifier)
    }

    private func endActiveTask(reason: String) {
        lock.lock()
        let identifier = activeTaskID
        let previousReason = activeReason
        activeUses = 0
        activeTaskID = invalidIdentifier
        activeReason = ""
        lock.unlock()
        guard identifier != invalidIdentifier else { return }
        NSLog("%@ expiring background task (reason: %@, was: %@)", logName, reason, previousReason)
        end(identifier)
    }
}
