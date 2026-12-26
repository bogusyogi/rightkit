#if os(macOS)
import Foundation
import RightKitSystem
import RightKitWatch

/// Keeps the Desktop chat records of the signed-in Claude account mirrored while live sync is on,
/// and after an account switch mirrors once and reopens what was open.
@MainActor
public final class RightKitClaudeChatMirror {
    public struct Host {
        /// Claude's Application Support folder.
        public var claudeSupport: @MainActor () -> URL
        /// The account Claude Desktop is signed in to.
        public var account: @MainActor () -> String?
        /// Posted when that account changed.
        public var accountChanged: Notification.Name
        /// Blocks; the number of records copied, or nil when it failed.
        public var mirror: @Sendable () -> Int?
        public var copied: @MainActor (Int) -> Void
        public var reopens: @MainActor () -> Bool
        public var reopen: @MainActor () -> Void
        /// Run at start and stop, for the account scan and offer that belong with the mirror.
        public var started: @MainActor () -> Void
        public var stopped: @MainActor () -> Void

        public init(
            claudeSupport: @escaping @MainActor () -> URL,
            account: @escaping @MainActor () -> String?,
            accountChanged: Notification.Name,
            mirror: @escaping @Sendable () -> Int?,
            copied: @escaping @MainActor (Int) -> Void,
            reopens: @escaping @MainActor () -> Bool,
            reopen: @escaping @MainActor () -> Void,
            started: @escaping @MainActor () -> Void = {},
            stopped: @escaping @MainActor () -> Void = {}
        ) {
            self.claudeSupport = claudeSupport
            self.account = account
            self.accountChanged = accountChanged
            self.mirror = mirror
            self.copied = copied
            self.reopens = reopens
            self.reopen = reopen
            self.started = started
            self.stopped = stopped
        }
    }

    public static let minInterval: TimeInterval = 20
    private static let reopenGap: TimeInterval = 90

    private let host: Host
    private let mirror: RightKitPacedTask
    private var stream: RightKitFolderEventStream?
    private var observer: NSObjectProtocol?
    private var watched: String?
    private var lastReopen: Date?
    public private(set) var liveSync = false

    public init(host: Host) {
        self.host = host
        mirror = RightKitPacedTask(minGap: Self.minInterval) {
            let run = host.mirror
            if let copied = await Task.detached(priority: .utility, operation: { run() }).value, copied > 0 {
                host.copied(copied)
            }
        }
    }

    public func start() {
        guard observer == nil else { return }
        host.started()
        observer = NotificationCenter.default.addObserver(
            forName: host.accountChanged, object: nil, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.accountChanged() }
        }
        if liveSync { startWatching() }
    }

    public func stop() {
        stopWatching()
        host.stopped()
        if let observer { NotificationCenter.default.removeObserver(observer) }
        observer = nil
    }

    public func setLiveSync(_ on: Bool) {
        guard on != liveSync else { return }
        liveSync = on
        guard observer != nil else { return }
        if on { startWatching() } else { stopWatching() }
    }

    private func startWatching() {
        rewatch()
        mirror.request(force: true)
    }

    private func stopWatching() {
        stream?.stop()
        stream = nil
        mirror.cancelPending()
    }

    private func rewatch() {
        let account = host.account()
        guard account != watched || stream == nil else { return }
        stream?.stop()
        stream = nil
        watched = account
        guard let account else { return }
        let folder = host.claudeSupport().appendingPathComponent("claude-code-sessions/\(account)").path
        stream = RightKitFolderEventStream(
            path: folder, latency: 3,
            include: { path, kind in
                RightKitClaudeDesktopSessionFiles.affectsRecords(path: path, kind: kind, account: account)
            }
        ) { [weak self] in
            self?.mirror.request()
        }
    }

    private func accountChanged() {
        Task { @MainActor in
            try? await Task.sleep(nanoseconds: 5_000_000_000)
            if liveSync { rewatch() }
            await mirror.request(force: true).value
            guard host.reopens() else { return }
            if let last = lastReopen, Date().timeIntervalSince(last) < Self.reopenGap { return }
            lastReopen = Date()
            host.reopen()
        }
    }
}

/// Runs `work` as Claude Code sessions come, go and stay busy in `folder`: at once (paced) when a
/// session file appears or disappears, and at most every ten minutes for one that only changes.
@MainActor
public final class RightKitClaudeSessionRemember {
    private static let busyGap: TimeInterval = 600

    private let folder: @MainActor () -> String
    private let remember: RightKitPacedTask
    private var streams: [RightKitFolderEventStream] = []

    public init(folder: @escaping @MainActor () -> String, minGap: TimeInterval = 30,
                work: @escaping @Sendable () -> Void) {
        self.folder = folder
        remember = RightKitPacedTask(minGap: minGap) {
            await Task.detached(priority: .utility, operation: { work() }).value
        }
    }

    public func start() {
        guard streams.isEmpty else { return }
        let path = folder()
        if let structural = RightKitFolderEventStream(
            path: path, latency: 3,
            include: { _, kind in !kind.isDisjoint(with: [.created, .removed, .renamed]) },
            handler: { [weak self] in self?.remember.request() }
        ) { streams.append(structural) }
        if let busy = RightKitFolderEventStream(path: path, latency: 3, handler: { [weak self] in
            guard let self else { return }
            if let last = self.remember.lastFinish,
               ProcessInfo.processInfo.systemUptime - last < Self.busyGap { return }
            self.remember.request()
        }) { streams.append(busy) }
    }

    public func stop() {
        streams.forEach { $0.stop() }
        streams = []
    }
}
#endif
