#if !os(watchOS)
import Foundation
import Network
import Observation

public struct LocalBackgroundGitSyncLabels: Sendable {
    public var skippedOff: String
    public var skippedNotWiFi: String
    public var skippedLowPower: String
    public var failed: @Sendable (_ reason: String) -> String
    public var unexpectedResult: String
    public var unknownError: String
    public var unknownOutcome: String
    public var cancelled: String
    public var timedOut: String
    public var synced: @Sendable (_ count: Int) -> String

    public init(
        skippedOff: String,
        skippedNotWiFi: String,
        skippedLowPower: String,
        failed: @escaping @Sendable (_ reason: String) -> String,
        unexpectedResult: String,
        unknownError: String,
        unknownOutcome: String,
        cancelled: String,
        timedOut: String,
        synced: @escaping @Sendable (_ count: Int) -> String
    ) {
        self.skippedOff = skippedOff
        self.skippedNotWiFi = skippedNotWiFi
        self.skippedLowPower = skippedLowPower
        self.failed = failed
        self.unexpectedResult = unexpectedResult
        self.unknownError = unknownError
        self.unknownOutcome = unknownOutcome
        self.cancelled = cancelled
        self.timedOut = timedOut
        self.synced = synced
    }
}

public typealias LocalBackgroundGitSyncHandler = @Sendable (_ isCancelled: @Sendable () -> Bool) async -> Bool

public struct LocalBackgroundGitSyncHost: Sendable {
    public var enabledKey: String
    public var wifiOnlyKey: String
    public var labels: LocalBackgroundGitSyncLabels
    public var bridge: @Sendable () -> LocalRuntimeBridge
    public var git: @Sendable () -> LocalGitService
    public var token: @Sendable () -> String?
    public var workspaceRoots: @MainActor @Sendable () -> [URL]
    public var schedule: @MainActor @Sendable (_ enabled: Bool, _ handler: @escaping LocalBackgroundGitSyncHandler) -> Void

    public init(
        enabledKey: String,
        wifiOnlyKey: String,
        labels: LocalBackgroundGitSyncLabels,
        bridge: @escaping @Sendable () -> LocalRuntimeBridge,
        git: @escaping @Sendable () -> LocalGitService,
        token: @escaping @Sendable () -> String?,
        workspaceRoots: @escaping @MainActor @Sendable () -> [URL],
        schedule: @escaping @MainActor @Sendable (_ enabled: Bool, _ handler: @escaping LocalBackgroundGitSyncHandler) -> Void
    ) {
        self.enabledKey = enabledKey
        self.wifiOnlyKey = wifiOnlyKey
        self.labels = labels
        self.bridge = bridge
        self.git = git
        self.token = token
        self.workspaceRoots = workspaceRoots
        self.schedule = schedule
    }
}

@MainActor
@Observable
public final class LocalBackgroundGitSyncModel {
    public var isEnabled: Bool {
        didSet {
            UserDefaults.standard.set(isEnabled, forKey: host.enabledKey)
            configureBackgroundTask()
        }
    }

    public var wifiOnly: Bool {
        didSet { UserDefaults.standard.set(wifiOnly, forKey: host.wifiOnlyKey) }
    }

    public private(set) var lastResult: String?
    public private(set) var isRunning = false
    public private(set) var completedCount = 0

    @ObservationIgnored private var currentSyncId: String?
    @ObservationIgnored private let host: LocalBackgroundGitSyncHost

    public init(host: LocalBackgroundGitSyncHost) {
        self.host = host
        let defaults = UserDefaults.standard
        isEnabled = defaults.bool(forKey: host.enabledKey)
        wifiOnly = (defaults.object(forKey: host.wifiOnlyKey) as? Bool) ?? true
    }

    /// Syncing by hand needs a signed-in GitHub account and no sync already running.
    public func canSync(isConnected: Bool) -> Bool { isConnected && !isRunning }

    public func syncNow(workspaceRoots: [URL], token: String) async {
        completedCount = 0
        guard isEnabled else {
            lastResult = host.labels.skippedOff
            return
        }
        guard !isRunning else { return }
        if wifiOnly, await Self.networkIsNotWiFi() {
            lastResult = host.labels.skippedNotWiFi
            return
        }
        if ProcessInfo.processInfo.isLowPowerModeEnabled {
            lastResult = host.labels.skippedLowPower
            return
        }

        let syncId = UUID().uuidString
        currentSyncId = syncId
        isRunning = true
        defer {
            isRunning = false
            currentSyncId = nil
        }
        let targets = workspaceRoots.map {
            LocalRuntimeBridge.BackgroundSyncTarget(workspaceRoot: $0.path, remote: "origin", token: token)
        }
        do {
            let value = try await host.bridge().runBackgroundSync(
                syncId: syncId, targets: targets, deadlineMs: 20000)
            lastResult = summarize(value)
        } catch {
            lastResult = host.labels.failed(error.localizedDescription)
        }
    }

    public func cancel() {
        guard let currentSyncId else { return }
        _ = host.bridge().cancelBackgroundSync(syncId: currentSyncId)
    }

    public func configureBackgroundTask() {
        let host = host
        host.schedule(isEnabled) { isCancelled in
            guard let token = host.token() else { return false }
            let roots = await Self.roots(of: host)
            guard !roots.isEmpty else { return false }

            let finished = FinishedFlag()
            let work = Task { @MainActor () -> Bool in
                await self.syncNow(workspaceRoots: roots, token: token)
                finished.set()
                return self.completedCount > 0
            }
            while !finished.get() {
                if isCancelled() {
                    await self.cancel()
                    break
                }
                try? await Task.sleep(for: .milliseconds(250))
            }
            return await work.value
        }
    }

    private func summarize(_ value: Any?) -> String {
        guard let results = value as? [[String: Any]] else { return host.labels.unexpectedResult }
        var completed = 0
        var cancelled = false
        var timedOut = false
        var failure: String?
        for result in results {
            let outcome = result["outcome"] as? [String: Any]
            switch outcome?["kind"] as? String {
            case "completed": completed += 1
            case "cancelled": cancelled = true
            case "timedOut": timedOut = true
            case "failed": failure = failure ?? (outcome?["message"] as? String ?? host.labels.unknownError)
            default: failure = failure ?? host.labels.unknownOutcome
            }
        }
        completedCount = completed
        if let failure { return host.labels.failed(failure) }
        if cancelled { return host.labels.cancelled }
        if timedOut { return host.labels.timedOut }
        return host.labels.synced(completed)
    }

    private static func networkIsNotWiFi() async -> Bool {
        let monitor = NWPathMonitor()
        let path: NWPath = await withCheckedContinuation { continuation in
            let once = FinishedFlag()
            monitor.pathUpdateHandler = { path in
                if once.setIfUnset() { continuation.resume(returning: path) }
            }
            monitor.start(queue: DispatchQueue.global(qos: .utility))
        }
        monitor.cancel()
        return path.isExpensive || !path.usesInterfaceType(.wifi)
    }

    private nonisolated static func roots(of host: LocalBackgroundGitSyncHost) async -> [URL] {
        let roots = await host.workspaceRoots()
        let git = host.git()
        var result: [URL] = []
        for root in roots {
            guard let discovery = try? await git.discover(workspace: root),
                  discovery.remotes.contains(where: { $0.name == "origin" && $0.url != nil })
            else { continue }
            result.append(root)
        }
        return result
    }
}

private final class FinishedFlag: @unchecked Sendable {
    private let lock = NSLock()
    private var value = false

    func set() {
        lock.lock()
        value = true
        lock.unlock()
    }

    func get() -> Bool {
        lock.lock()
        defer { lock.unlock() }
        return value
    }

    func setIfUnset() -> Bool {
        lock.lock()
        defer { lock.unlock() }
        if value { return false }
        value = true
        return true
    }
}
#endif
