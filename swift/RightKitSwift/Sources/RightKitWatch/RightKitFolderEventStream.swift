#if os(macOS)
import CoreServices
import Foundation

/// Calls `handler` on the main actor after changes under a folder, one call for a burst.
@MainActor
public final class RightKitFolderEventStream {
    private var watcher: RightKitWatcher?
    private var consumer: Task<Void, Never>?
    private var handlerQueued = false
    private let handler: @MainActor () -> Void
    private let include: ((String, RightKitWatchItemKind) -> Bool)?

    /// Nil when `path` is not a folder or cannot be watched.
    public init?(
        path: String, latency: TimeInterval,
        include: ((String, RightKitWatchItemKind) -> Bool)? = nil,
        handler: @escaping @MainActor () -> Void
    ) {
        var isDirectory: ObjCBool = false
        guard FileManager.default.fileExists(atPath: path, isDirectory: &isDirectory),
              isDirectory.boolValue else { return nil }
        self.handler = handler
        self.include = include
        guard let watcher = try? RightKitWatcher(RightKitWatchConfiguration(
            paths: [path], sinceWhen: .sinceNow, latency: latency, watchRoot: false
        )) else { return nil }
        self.watcher = watcher
        consumer = Task { @MainActor [weak self] in
            for await event in watcher.events {
                guard let self else { return }
                switch event {
                case let .item(path, kind, _):
                    if let include = self.include, !include(path, kind) { break }
                    self.changed()
                case .mustRescan:
                    self.changed()
                case .historyDone, .rootChanged:
                    break
                }
            }
        }
    }

    private func changed() {
        guard !handlerQueued else { return }
        handlerQueued = true
        DispatchQueue.main.async { [weak self] in
            MainActor.assumeIsolated {
                guard let self else { return }
                self.handlerQueued = false
                if self.watcher != nil { self.handler() }
            }
        }
    }

    public func stop() {
        consumer?.cancel()
        consumer = nil
        watcher?.stop()
        watcher = nil
    }
}

/// Runs `work` when asked, never two at once and no sooner than `minGap` after the last run ended.
/// Requests made while it runs are served by one further run.
@MainActor
public final class RightKitPacedTask {
    private let minGap: TimeInterval
    private let work: @MainActor () async -> Void
    private var drainer: Task<Void, Never>?
    private var delay: Task<Void, Never>?
    private var dirty = false
    private var forced = false
    public private(set) var lastFinish: TimeInterval?

    public init(minGap: TimeInterval, work: @escaping @MainActor () async -> Void) {
        self.minGap = minGap
        self.work = work
    }

    /// `force` skips the gap. The task returned ends when nothing is left to run.
    @discardableResult
    public func request(force: Bool = false) -> Task<Void, Never> {
        dirty = true
        if force {
            forced = true
            delay?.cancel()
        }
        if let drainer { return drainer }
        let task: Task<Void, Never> = Task { @MainActor [weak self] in
            guard let self else { return }
            await self.drain()
        }
        drainer = task
        return task
    }

    public func cancelPending() {
        dirty = false
        forced = false
        delay?.cancel()
    }

    private func drain() async {
        while dirty {
            if !forced, let lastFinish {
                let remaining = minGap - (ProcessInfo.processInfo.systemUptime - lastFinish)
                if remaining > 0 {
                    let wait = Task { _ = try? await Task.sleep(nanoseconds: UInt64(remaining * 1_000_000_000)) }
                    delay = wait
                    await wait.value
                    delay = nil
                    continue
                }
            }
            dirty = false
            forced = false
            await work()
            lastFinish = ProcessInfo.processInfo.systemUptime
        }
        drainer = nil
    }
}
#endif
