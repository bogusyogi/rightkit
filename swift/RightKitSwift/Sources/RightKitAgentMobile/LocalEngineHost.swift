#if !os(watchOS)
import Foundation
import Observation

@MainActor
@Observable
public final class LocalEngineHost {
    public private(set) var runtime: LocalRuntime?
    public private(set) var isRunning = false
    public private(set) var toolNames: [String] = []
    private var configuration: LocalRuntime.Configuration?
    private var engine: LocalAgentEngine?
    private var pollTask: Task<Void, Never>?
    @ObservationIgnored private let lifetime = LocalRuntimeLifetimeCoordinator(
        idleGrace: LocalRuntimeLifetimeCoordinator.defaultIdleGrace
    )

    public init() {}

    public func launch(configuration: LocalRuntime.Configuration, engine: LocalAgentEngine) async throws -> LocalRuntime {
        self.configuration = configuration
        self.engine = engine
        let created = try LocalRuntime(configuration: configuration, engine: engine)
        runtime = created
        toolNames = await created.toolNames()
        return created
    }

    public func relaunch() async throws -> Bool {
        guard runtime == nil, let configuration, let engine else { return false }
        let fresh = try LocalRuntime(configuration: configuration, engine: engine)
        runtime = fresh
        toolNames = await fresh.toolNames()
        return true
    }

    /// The workspace trust the open or idle-stopped engine was configured with; nil when there is none.
    var workspaceTrust: String? { configuration?.workspaceTrust }

    /// Lets the engine go so the next turn reopens it with `trust`, from `checkpoint`. The caller shuts
    /// the old runtime down.
    func reopenNextTurn(trust: String, checkpoint: String?) {
        configuration?.workspaceTrust = trust
        if let checkpoint { configuration?.checkpointJson = checkpoint }
        runtime = nil
        isRunning = false
    }

    public func markRunning() {
        isRunning = true
    }

    public func syncForegroundLease(onScreen: Bool) {
        if onScreen {
            lifetime.acquireLease("foreground")
        } else {
            lifetime.releaseLease("foreground")
        }
    }

    public func watch(onExpired: @escaping @MainActor () async -> Void) {
        lifetime.startWatching(onExpired: onExpired)
    }

    public func stopWatching() {
        lifetime.stopWatching()
    }

    public func startPolling(_ tick: @escaping @MainActor () async -> Void) {
        pollTask?.cancel()
        pollTask = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(250))
                guard self != nil else { return }
                await tick()
            }
        }
    }

    public func stopPolling() {
        pollTask?.cancel()
        pollTask = nil
    }

    public func beginTurn() {
        lifetime.beginTurn()
    }

    public func endTurn() {
        lifetime.endTurn()
    }

    public func retire(_ idleRuntime: LocalRuntime, checkpoint: String?) -> Bool {
        guard lifetime.isIdle, let current = runtime, current === idleRuntime else { return false }
        configuration?.checkpointJson = checkpoint
        runtime = nil
        isRunning = false
        return true
    }

    public func shutDown() async {
        await runtime?.shutDown()
        runtime = nil
        configuration = nil
        lifetime.stopWatching()
        isRunning = false
    }
}
#endif
