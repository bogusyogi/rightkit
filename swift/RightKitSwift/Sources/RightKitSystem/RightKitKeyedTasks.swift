import Foundation

/// One in-flight task per key. Cancelling a key moves it to a new generation, so a result that
/// arrives late can tell it is no longer wanted.
@MainActor
public final class RightKitKeyedTasks {
    private var tasks: [String: Task<Void, Never>] = [:]
    private var generations: [String: Int] = [:]

    public init() {}

    public var runningKeys: [String] { tasks.keys.sorted() }

    public func task(for key: String) -> Task<Void, Never>? { tasks[key] }

    public func generation(for key: String) -> Int { generations[key, default: 0] }

    public func isCurrent(_ generation: Int, for key: String) -> Bool { generations[key, default: 0] == generation }

    /// Starts `work` for `key`, or returns the task already running. `ended` runs after it, only if
    /// the key was not cancelled meanwhile.
    @discardableResult
    public func begin(
        _ key: String, work: @escaping @MainActor (_ generation: Int) async -> Void,
        ended: @escaping @MainActor () -> Void
    ) -> Task<Void, Never> {
        if let task = tasks[key] { return task }
        let generation = generations[key, default: 0]
        let task = Task { [weak self] in
            await work(generation)
            guard let self, self.isCurrent(generation, for: key) else { return }
            self.tasks.removeValue(forKey: key)
            ended()
        }
        tasks[key] = task
        return task
    }

    public func cancel(_ key: String) {
        generations[key, default: 0] += 1
        tasks.removeValue(forKey: key)?.cancel()
    }

    public func cancelAll() {
        for key in Array(tasks.keys) { cancel(key) }
    }
}

/// When a periodic reading is due.
public enum RightKitRefreshCadence {
    public static func shouldRefresh(
        isBusy: Bool, sinceLastAttempt: TimeInterval, idleInterval: TimeInterval,
        busyInterval: TimeInterval = 0, resetDue: Bool = false
    ) -> Bool {
        if resetDue { return true }
        if isBusy { return sinceLastAttempt >= busyInterval }
        return sinceLastAttempt >= idleInterval
    }

    /// Whether any reset time fell between the last attempt and now.
    public static func hasRolledOver(_ resets: some Sequence<Date>, since last: Date?, at now: Date) -> Bool {
        guard let last else { return false }
        return resets.contains { $0 > last && $0 <= now }
    }
}
