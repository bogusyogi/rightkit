#if !os(watchOS)
import Foundation

@MainActor
public final class LocalRuntimeLifetimeCoordinator {
    public static let defaultIdleGrace: TimeInterval = 90

    private let idleGrace: TimeInterval
    private var lastActivity = Date()
    private var activeLeases: Set<String> = []
    private var activeTurn = false
    private var idleCheckTask: Task<Void, Never>?

    private var onIdleExpired: (@MainActor () async -> Void)?

    public init(idleGrace: TimeInterval = LocalRuntimeLifetimeCoordinator.defaultIdleGrace) {
        self.idleGrace = idleGrace
    }

    deinit {
        idleCheckTask?.cancel()
    }

    public func noteActivity() {
        lastActivity = Date()
    }

    public func beginTurn() {
        activeTurn = true
        noteActivity()
    }

    public func endTurn() {
        activeTurn = false
        noteActivity()
    }

    public func acquireLease(_ leaseID: String) {
        activeLeases.insert(leaseID)
        noteActivity()
    }

    public func releaseLease(_ leaseID: String) {
        activeLeases.remove(leaseID)
        noteActivity()
    }

    public var hasActiveLease: Bool {
        !activeLeases.isEmpty
    }

    public var isIdle: Bool {
        !activeTurn && activeLeases.isEmpty
    }

    public var shouldTeardown: Bool {
        isIdle && Date().timeIntervalSince(lastActivity) >= idleGrace
    }

    public var timeUntilTeardown: TimeInterval? {
        guard isIdle else { return nil }
        let elapsed = Date().timeIntervalSince(lastActivity)
        return max(0, idleGrace - elapsed)
    }

    public func startWatching(onExpired: @escaping @MainActor () async -> Void) {
        idleCheckTask?.cancel()
        onIdleExpired = onExpired
        scheduleNextCheck()
    }

    public func stopWatching() {
        idleCheckTask?.cancel()
        idleCheckTask = nil
        onIdleExpired = nil
    }

    private func scheduleNextCheck() {
        idleCheckTask?.cancel()
        let delay = timeUntilTeardown ?? idleGrace
        idleCheckTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(max(0.1, delay)))
            guard !Task.isCancelled, let self else { return }
            if self.shouldTeardown {
                let action = self.onIdleExpired
                self.onIdleExpired = nil
                await action?()
            } else {
                self.scheduleNextCheck()
            }
        }
    }
}
#endif
