#if os(macOS)
import AppKit
import Combine
import Darwin
import Foundation
import RightKitWatch

/// Where one Codex profile keeps its sessions and stores.
public struct RightKitCodexMonitorProfile: Sendable {
    public var id: String
    public var displayName: String
    public var configDirectory: URL
    public var stateStore: URL
    public var desktopStore: URL

    public init(id: String, displayName: String, configDirectory: URL,
                stateStore: URL, desktopStore: URL) {
        self.id = id
        self.displayName = displayName
        self.configDirectory = configDirectory
        self.stateStore = stateStore
        self.desktopStore = desktopStore
    }
}

/// Words the Codex monitor shows. The host localizes them.
public struct RightKitCodexActivityLabels: Sendable {
    public var working: String
    public var complete: String
    public var desktopThread: String

    public init(working: String, complete: String, desktopThread: String = "Codex") {
        self.working = working
        self.complete = complete
        self.desktopThread = desktopThread
    }
}

@MainActor
public final class RightKitCodexActivityMonitor: ObservableObject, RightKitAgentActivityMonitor {
    @Published public private(set) var sessions: [RightKitAgentSession] = []
    public var sessionsPublisher: AnyPublisher<[RightKitAgentSession], Never> { $sessions.eraseToAnyPublisher() }

    private let stateStore: URL
    private let desktopStore: URL
    private let profile: RightKitCodexMonitorProfile
    private let interval: TimeInterval
    private let staleAfter: TimeInterval
    private let cadence: RightKitActivityCadence
    private let labels: () -> RightKitCodexActivityLabels
    private let report: (String) -> Void
    private var timer: Timer?
    private var timerSeconds: TimeInterval = 0
    private var deadline: Timer?
    private var desktopRunning = false
    private var workspaceObservers: [NSObjectProtocol] = []
    private var revealObserver: NSObjectProtocol?
    private var sessionsWatcher: RightKitWatcher?
    private static let desktopBundleID = "com.openai.codex"

    public init(
        profile: RightKitCodexMonitorProfile,
        interval: TimeInterval = 2,
        staleAfter: TimeInterval = 8,
        queueLabel: String,
        cadence: RightKitActivityCadence,
        labels: @escaping () -> RightKitCodexActivityLabels,
        report: @escaping (String) -> Void = { _ in }
    ) {
        self.profile = profile
        self.stateStore = profile.stateStore
        self.desktopStore = profile.desktopStore
        self.interval = interval
        self.staleAfter = staleAfter
        self.readQueue = DispatchQueue(label: queueLabel, qos: .utility)
        self.cadence = cadence
        self.labels = labels
        self.report = report
    }

    public func start() {
        generation += 1
        desktopRunning = NSWorkspace.shared.runningApplications
            .contains { $0.bundleIdentifier == Self.desktopBundleID }
        rescan()
        startTimer()
        watchForCodex()
    }

    public func stop() {
        generation += 1
        stopTimer()
        for observer in workspaceObservers {
            NSWorkspace.shared.notificationCenter.removeObserver(observer)
        }
        workspaceObservers = []
        if let revealObserver {
            NotificationCenter.default.removeObserver(revealObserver)
            self.revealObserver = nil
        }
        sessionsWatcher?.stop()
        sessionsWatcher = nil
    }

    private func startTimer(active: Bool = false) {
        let seconds = cadence.seconds(active ? interval : interval * 1.5)
        if timer != nil, timerSeconds == seconds { return }
        timer?.invalidate()
        timerSeconds = seconds
        let timer = Timer(timeInterval: seconds, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.rescan() }
        }
        RunLoop.main.add(timer, forMode: .common)
        self.timer = timer
    }

    private func stopTimer() {
        timer?.invalidate()
        timer = nil
        deadline?.invalidate()
        deadline = nil
    }

    private func wake() {
        guard timer == nil else { return }
        startTimer()
        rescan()
    }

    private func watchForCodex() {
        guard workspaceObservers.isEmpty else { return }
        let center = NSWorkspace.shared.notificationCenter
        let note: (Notification, Bool) -> Void = { [weak self] notification, running in
            let app = notification.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication
            guard app?.bundleIdentifier == Self.desktopBundleID else { return }
            MainActor.assumeIsolated {
                guard let self else { return }
                self.desktopRunning = running
                if running { self.wake() } else { self.rescan() }
            }
        }
        workspaceObservers = [
            center.addObserver(forName: NSWorkspace.didLaunchApplicationNotification,
                               object: nil, queue: .main) { note($0, true) },
            center.addObserver(forName: NSWorkspace.didTerminateApplicationNotification,
                               object: nil, queue: .main) { note($0, false) },
        ]
        revealObserver = NotificationCenter.default.addObserver(
            forName: cadence.revealed, object: nil, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.rescan() }
        }

        let sessions = profile.configDirectory.appendingPathComponent("sessions")
        guard sessionsWatcher == nil, FileManager.default.fileExists(atPath: sessions.path) else { return }
        sessionsWatcher = try? RightKitWatcher(
            RightKitWatchConfiguration(paths: [sessions.path], latency: 0.5, noDefer: true),
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.wake() }
        }
    }

    private let readQueue: DispatchQueue
    private let storeCache = RightKitCodexStoreCache()
    private var reading = false
    private var generation = 0

    private var entered: [String: (state: RightKitAgentSession.State, at: Date)] = [:]

    private func rescan() {
        guard !reading else { return }
        reading = true
        let issued = generation
        let stateStore = stateStore, desktopStore = desktopStore
        let staleAfter = staleAfter, profile = profile, cache = storeCache
        let labels = self.labels()
        readQueue.async { [weak self] in
            let read = Self.decide(stateStore: stateStore, desktopStore: desktopStore,
                                   staleAfter: staleAfter, profile: profile, labels: labels,
                                   cache: cache)
            DispatchQueue.main.async {
                MainActor.assumeIsolated { self?.apply(read.sessions, basis: read.basis, issued: issued) }
            }
        }
    }

    private func apply(_ read: [RightKitAgentSession], basis: [String: String], issued: Int) {
        reading = false
        guard issued == generation else { return }
        let found = Self.settled(read, entered: &entered)
        if found.isEmpty, !desktopRunning { stopTimer() } else if timer != nil {
            let active = found.contains { $0.state == .busy || $0.state == .waiting }
            startTimer(active: active)
            deadline?.invalidate()
            deadline = nil
            if active {
                let once = Timer(timeInterval: staleAfter + 0.1, repeats: false) { [weak self] _ in
                    MainActor.assumeIsolated { self?.rescan() }
                }
                RunLoop.main.add(once, forMode: .common)
                deadline = once
            }
        }
        guard found != sessions else { return }
        let summary = found.map { "\($0.name)=\($0.state) (\(basis[$0.id] ?? "unknown"))" }.joined(separator: " ")
        report(summary)
        sessions = found
    }

    public nonisolated static func read(stateStore: URL, desktopStore: URL,
                     staleAfter: TimeInterval, now: Date = Date(),
                     profile: RightKitCodexMonitorProfile,
                     labels: RightKitCodexActivityLabels,
                     cache: RightKitCodexStoreCache = RightKitCodexStoreCache(),
                     openRollouts: Set<String>? = nil) -> [RightKitAgentSession] {
        decide(stateStore: stateStore, desktopStore: desktopStore, staleAfter: staleAfter, now: now,
               profile: profile, labels: labels, cache: cache, openRollouts: openRollouts).sessions
    }

    public nonisolated static func decide(stateStore: URL, desktopStore: URL,
                     staleAfter: TimeInterval, now: Date = Date(),
                     profile: RightKitCodexMonitorProfile,
                     labels: RightKitCodexActivityLabels,
                     cache: RightKitCodexStoreCache = RightKitCodexStoreCache(),
                     openRollouts: Set<String>? = nil) -> (sessions: [RightKitAgentSession], basis: [String: String]) {
        var found: [RightKitAgentSession] = []
        var basis: [String: String] = [:]
        var drawn: Set<String> = []

        let openRollouts = openRollouts ?? cache.openRollouts(
            under: profile.configDirectory.appendingPathComponent("sessions")
        )
        for conversation in liveConversations(cache.recentThreads(in: stateStore),
                                              staleAfter: staleAfter, now: now, cache: cache,
                                              openRollouts: openRollouts) {
            let root = conversation.root
            let handle = root.rollout?.lastPathComponent ?? root.id
            guard let session = session(id: "\(profile.id).\(handle)",
                                        name: root.label(fallback: profile.displayName),
                                        modified: conversation.at, state: conversation.state,
                                        staleAfter: staleAfter, now: now, labels: labels,
                                        allowStale: conversation.isOpen)
            else { continue }
            found.append(session)
            basis[session.id] = conversation.basis
            drawn.formUnion(conversation.members)
        }

        if let desktop = cache.newestDesktopThread(in: desktopStore, fallbackTitle: labels.desktopThread),
           desktop.threadID.isEmpty || !drawn.contains(desktop.threadID),
           let session = session(id: "\(profile.id).desktop", name: desktop.title,
                                 modified: desktop.updatedAt, state: .busy,
                                 staleAfter: staleAfter, now: now, labels: labels) {
            found.append(session)
            basis[session.id] = "desktop store thread, mtime \(Int(now.timeIntervalSince(desktop.updatedAt)))s ago"
        }

        let sorted = found.sorted { $0.since == $1.since ? $0.id < $1.id : $0.since > $1.since }
        return (sorted, basis)
    }

    public struct Conversation {
        public let root: RightKitCodexThread
        public let at: Date
        public let state: RightKitAgentSession.State
        public let members: Set<String>
        public let isOpen: Bool
        public let basis: String
    }

    public nonisolated static func liveConversations(_ threads: [RightKitCodexThread],
                                  staleAfter: TimeInterval,
                                  now: Date,
                                  cache: RightKitCodexStoreCache = RightKitCodexStoreCache(),
                                  openRollouts: Set<String> = []) -> [Conversation] {
        let byID = Dictionary(threads.filter { !$0.id.isEmpty }.map { ($0.id, $0) },
                              uniquingKeysWith: { first, _ in first })

        func root(of thread: RightKitCodexThread) -> RightKitCodexThread {
            var current = thread
            var seen: Set<String> = [thread.key]
            while let parent = current.parentID, let next = byID[parent],
                  seen.insert(next.key).inserted {
                current = next
            }
            return current
        }

        var newest: [String: Date] = [:]
        var roots: [String: RightKitCodexThread] = [:]
        var members: [String: Set<String>] = [:]
        var busyRoots: Set<String> = []
        var openRoots: Set<String> = []
        var busyWhy: [String: String] = [:]
        let rollouts = Set(threads.compactMap { $0.rollout?.path })
        for thread in threads {
            guard let rollout = thread.rollout,
                  let modified = RightKitCodexStoreCache.fileStamp(rollout.path)?.modified
            else { continue }
            let activity = cache.rolloutState(of: rollout, keeping: rollouts)
            let isRecent = now.timeIntervalSince(modified) <= staleAfter
            guard isRecent || (openRollouts.contains(rollout.path) && activity == .busy)
            else { continue }
            let root = root(of: thread)
            guard !root.isHelper else { continue }
            roots[root.key] = root
            members[root.key, default: []].formUnion([thread.id, root.id].filter { !$0.isEmpty })
            if activity == .busy || thread.key != root.key {
                busyRoots.insert(root.key)
                if busyWhy[root.key] == nil {
                    let source = isRecent
                        ? "rollout mtime \(Int(now.timeIntervalSince(modified)))s ago"
                        : "rollout held open by codex process"
                    busyWhy[root.key] = activity == .busy
                        ? "rollout event task_started, \(source)"
                        : "subagent thread of root, \(source)"
                }
            }
            if openRollouts.contains(rollout.path), activity == .busy {
                openRoots.insert(root.key)
            }
            if newest[root.key].map({ $0 < modified }) ?? true { newest[root.key] = modified }
        }

        let live = Set(roots.values.compactMap { $0.rollout?.path })
        return roots.compactMap { key, root in
            guard let at = newest[key] else { return nil }
            let decided: (state: RightKitAgentSession.State, why: String) = busyRoots.contains(key)
                ? (state: .busy, why: busyWhy[key] ?? "busy")
                : decision(of: root, staleAfter: staleAfter, now: now, cache: cache, live: live)
            return Conversation(root: root, at: at,
                                state: decided.state,
                                members: members[key] ?? [],
                                isOpen: openRoots.contains(key),
                                basis: decided.why)
        }
    }

    public static func settled(_ sessions: [RightKitAgentSession],
                        entered: inout [String: (state: RightKitAgentSession.State, at: Date)])
    -> [RightKitAgentSession] {
        var next: [String: (state: RightKitAgentSession.State, at: Date)] = [:]
        let settled = sessions.map { session -> RightKitAgentSession in
            let held = entered[session.id]
            let at = held.flatMap { $0.state == session.state ? $0.at : nil } ?? session.since
            next[session.id] = (session.state, at)
            return RightKitAgentSession(id: session.id, name: session.name, detail: session.detail,
                                state: session.state, waitingFor: session.waitingFor,
                                since: at, processID: session.processID)
        }
        entered = next
        return settled.sorted { $0.since == $1.since ? $0.id < $1.id : $0.since > $1.since }
    }

    public nonisolated static func state(of root: RightKitCodexThread, staleAfter: TimeInterval, now: Date,
                      cache: RightKitCodexStoreCache, live: Set<String>) -> RightKitAgentSession.State {
        decision(of: root, staleAfter: staleAfter, now: now, cache: cache, live: live).state
    }

    public nonisolated static func decision(of root: RightKitCodexThread, staleAfter: TimeInterval, now: Date,
                      cache: RightKitCodexStoreCache, live: Set<String>) -> (state: RightKitAgentSession.State, why: String) {
        guard let rollout = root.rollout,
              let modified = RightKitCodexStoreCache.fileStamp(rollout.path)?.modified,
              now.timeIntervalSince(modified) <= staleAfter
        else { return (.busy, "rollout mtime missing or older than \(Int(staleAfter))s, held busy") }
        let age = Int(now.timeIntervalSince(modified))
        switch cache.rolloutState(of: rollout, keeping: live) {
        case .success: return (.success, "rollout event task_complete, mtime \(age)s ago")
        case .busy: return (.busy, "rollout event task_started, mtime \(age)s ago")
        case .none: return (.busy, "no task event in rollout, mtime \(age)s ago")
        }
    }

    public nonisolated static func session(
        id: String, name: String, modified: Date,
        state: RightKitAgentSession.State = .busy,
        staleAfter: TimeInterval, now: Date,
        labels: RightKitCodexActivityLabels,
        allowStale: Bool = false
    ) -> RightKitAgentSession? {
        guard allowStale || now.timeIntervalSince(modified) <= staleAfter else { return nil }

        return RightKitAgentSession(
            id: id,
            name: name,
            detail: state == .success ? labels.complete : labels.working,
            state: state,
            waitingFor: nil,
            since: modified
        )
    }
}
#endif
