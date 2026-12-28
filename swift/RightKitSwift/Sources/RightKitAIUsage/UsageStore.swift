#if os(macOS)
import AppKit
import Combine
import Foundation
import RightKitAgentSessions
import RightKitSystem
import os

/// Why a reading is missing or old. The host words it.
public enum UsageFailureReason: Equatable, Sendable {
    case signInNeeded
    case signedOut
    case accessDenied
    case rateLimited
    case noResponse
    case waitingForPrompt
    case unexpectedResponse
    case httpStatus(Int)
    case offline
    case other
}

/// What a host supplies to `UsageStore`.
public struct UsageStoreHost {
    /// The source of the signed-in Claude account; the book's other accounts are listed after it.
    public let claudeID: String
    /// Listed before every other source.
    public let firstID: String
    /// System sources read on every tick. The others are read every ten seconds.
    public let livelySystemIDs: Set<String>
    public let languageDidChange: Notification.Name
    public let failure: (UsageFailureReason) -> String
    /// The name of the signed-in account while other accounts are listed too.
    public let liveAccountName: (String) -> String
    public let isCommandInstalled: (_ command: String) -> Bool
    public let runInTerminal: @MainActor (_ command: String, _ opened: @escaping @MainActor (Bool) -> Void) -> Void
    /// Whether somebody looks at the details of the system sources.
    public let isDetailWanted: () -> Bool
    public let setDetailWanted: (_ hovering: Bool?, _ hubOpen: Bool?) -> Void
    public let onTick: @MainActor (Date) -> Void
    public let log: UsageLog

    public init(claudeID: String, firstID: String, livelySystemIDs: Set<String>, languageDidChange: Notification.Name,
                failure: @escaping (UsageFailureReason) -> String, liveAccountName: @escaping (String) -> String,
                isCommandInstalled: @escaping (_ command: String) -> Bool,
                runInTerminal: @escaping @MainActor (_ command: String, _ opened: @escaping @MainActor (Bool) -> Void) -> Void,
                isDetailWanted: @escaping () -> Bool,
                setDetailWanted: @escaping (_ hovering: Bool?, _ hubOpen: Bool?) -> Void,
                onTick: @escaping @MainActor (Date) -> Void, log: UsageLog) {
        self.claudeID = claudeID
        self.firstID = firstID
        self.livelySystemIDs = livelySystemIDs
        self.languageDidChange = languageDidChange
        self.failure = failure
        self.liveAccountName = liveAccountName
        self.isCommandInstalled = isCommandInstalled
        self.runInTerminal = runInTerminal
        self.isDetailWanted = isDetailWanted
        self.setDetailWanted = setDetailWanted
        self.onTick = onTick
        self.log = log
    }
}

/// The readings of every connected source: when each is read, what stays on show when a read fails, and which
/// account a reading belongs to.
@MainActor
public final class UsageStore: ObservableObject {
    @Published public private(set) var snapshots: [UsageSnapshot] = [] {
        didSet { updateNotchSnapshots() }
    }
    @Published public private(set) var notchSnapshots: [UsageSnapshot] = []
    @Published public private(set) var refreshing: Set<String> = []
    @Published private var refusedAccess: Set<String> = []
    @Published private var needsRenewal: Set<String> = []
    @Published public private(set) var signInFailed: Set<String> = []

    private var providers: [any UsageSource]

    public var claudeAccountBook: ClaudeAccountBook? {
        didSet {
            bookObserver = claudeAccountBook?.$revision.dropFirst().sink { [weak self] _ in
                MainActor.assumeIsolated { self?.reapplyNames() }
            }
        }
    }
    private var bookObserver: AnyCancellable?
    public var showsAllClaudeAccounts = true {
        didSet { if showsAllClaudeAccounts != oldValue { updateNotchSnapshots() } }
    }
    private var fetchedAccount: [String: String] = [:]

    private func reapplyNames() {
        let renamed = snapshots.map(named)
        if renamed != snapshots { snapshots = renamed }
        updateNotchSnapshots()
    }

    private func claudeAccountName() -> String? {
        guard let book = claudeAccountBook,
              let reader = providers.first(where: { $0.id == host.claudeID }) as? ClaudeUsageReader,
              let id = reader.trackedAccountID(), fetchedAccount[host.claudeID] == id else { return nil }
        let email = id == reader.profile.accountID() ? reader.profile.signedInAddress() : nil
        return book.activeName(id: id, email: email) ?? ClaudeAccountBook.defaultName(id: id)
    }

    public var nicknames: [String: String] = [:] {
        didSet {
            guard nicknames != oldValue else { return }
            snapshots = snapshots.map(named)
        }
    }

    private func named(_ snapshot: UsageSnapshot) -> UsageSnapshot {
        var snapshot = snapshot
        if let nickname = nicknames[snapshot.id] {
            snapshot.displayName = nickname
        } else if let provider = providers.first(where: { $0.id == snapshot.id }) {
            snapshot.displayName = provider.displayName
        }
        if snapshot.id == host.claudeID {
            snapshot.accountName = claudeAccountName()
        } else if let id = fetchedAccount[snapshot.id] {
            snapshot.accountName = claudeAccountBook?.activeName(id: id, email: nil)
        }
        return snapshot
    }

    public var knownIDs: [String] {
        Array(Set(providers.map(\.id) + snapshots.map(\.id)))
    }
    @Published public var disconnected: Set<String> = [] {
        didSet {
            guard disconnected != oldValue else { return }
            for id in disconnected.subtracting(oldValue) { cancelRefresh(providerID: id) }
            snapshots.removeAll { disconnected.contains($0.id) }
            refusedAccess.subtract(disconnected)
            for id in disconnected { lastGood.removeValue(forKey: id) }
            archive.save(lastGood)
            for provider in providers where oldValue.contains(provider.id) && !disconnected.contains(provider.id) {
                publish(Self.placeholder(provider))
            }
            let changed = disconnected.symmetricDifference(oldValue)
            if providers.contains(where: { changed.contains($0.id) && $0.kind == .usage }) {
                refreshNow()
            }
        }
    }

    @Published public var order: [String] = [] {
        didSet {
            guard order != oldValue else { return }
            snapshots = RightKitSavedOrder.arrange(snapshots, by: order, id: \.id)
        }
    }

    private var orderedProviders: [any UsageSource] {
        RightKitSavedOrder.arrange(providers, by: order, id: \.id)
    }

    public var isBusy: () -> Bool = { false }

    public var asksProviderOnLook: () -> Bool = { false }

    private let host: UsageStoreHost
    private let refreshInterval: TimeInterval
    private let busyRefreshInterval: TimeInterval
    private let staleAfter: TimeInterval
    private let idleRefreshInterval: TimeInterval
    private var lastAttempt: Date?
    private var lastWorkFinished: [String: Date] = [:]
    private let onLookInterval: TimeInterval
    private let pollingNow: () -> Date

    private let archive: UsageArchive
    private var lastGood: [String: (snapshot: UsageSnapshot, fetchedAt: Date)] = [:]
    private var timer: Timer?
    private var systemTimer: Timer?
    private let fetches = RightKitKeyedTasks()
    private var refreshTask: Task<Void, Never>?
    private var isRefreshing = false
    private var wakeObserver: NSObjectProtocol?
    private var languageObserver: NSObjectProtocol?

    private let refreshDeadline: TimeInterval
    private var deadlineTask: Task<Void, Never>?

    public init(
        providers: [any UsageSource],
        host: UsageStoreHost,
        refreshInterval: TimeInterval = 15,
        busyRefreshInterval: TimeInterval = 30,
        idleRefreshInterval: TimeInterval = 5 * 60,
        staleAfter: TimeInterval = 15 * 60,
        refreshDeadline: TimeInterval = 60,
        onLookInterval: TimeInterval = 15,
        archive: UsageArchive,
        disconnected: Set<String> = [],
        order: [String] = [],
        pollingNow: @escaping () -> Date = Date.init
    ) {
        self.host = host
        self.pollingNow = pollingNow
        self.providers = providers
        self.refreshInterval = refreshInterval
        self.busyRefreshInterval = busyRefreshInterval
        self.idleRefreshInterval = idleRefreshInterval
        self.staleAfter = staleAfter
        self.refreshDeadline = refreshDeadline
        self.onLookInterval = onLookInterval
        self.archive = archive

        _disconnected = Published(initialValue: disconnected)
        _order = Published(initialValue: order)
        lastGood = archive.load()
        if lastGood.keys.contains(where: disconnected.contains) {
            for id in disconnected { lastGood.removeValue(forKey: id) }
            archive.save(lastGood)
        }
        snapshots = orderedProviders.filter { !disconnected.contains($0.id) }.compactMap { provider in
            if !provider.isVisibleWhenAbsent && provider.account() == nil {
                return nil
            }
            guard let remembered = lastGood[provider.id] else { return Self.placeholder(provider) }
            return UsageArchive.stale(remembered)
        }
        updateNotchSnapshots()
    }

    private func claudeAccountCells(_ cell: UsageSnapshot) -> [UsageSnapshot] {
        if cell.id != host.claudeID, cell.accountID == nil, let own = fetchedAccount[cell.id] {
            var tagged = cell
            tagged.accountID = own
            return [tagged]
        }
        guard showsAllClaudeAccounts, cell.id == host.claudeID, let book = claudeAccountBook,
              let liveID = fetchedAccount[cell.id], let badge = book.badge(forID: liveID)
        else { return [cell] }
        let shown = fetchedAccount.filter { $0.key != cell.id && !disconnected.contains($0.key) }.values
        let others = book.otherAccountCells(template: cell, liveID: liveID).filter { other in
            !shown.contains { $0 == other.accountID }
        }
        guard !others.isEmpty else { return [cell] }
        var live = cell
        live.accountBadge = badge
        live.accountLive = true
        live.accountID = liveID
        if let name = live.accountName { live.accountName = host.liveAccountName(name) }
        return [live] + others
    }

    private func updateNotchSnapshots() {
        var cells = snapshots
        if !disconnected.contains(host.claudeID), cells.contains(where: { $0.id == host.claudeID }),
           let live = fetchedAccount[host.claudeID] {
            cells.removeAll { cell in
                fetchedAccount[cell.id] == live
                    && (providers.first { $0.id == cell.id } as? ClaudeUsageReader)?.profile.isManaged == true
            }
        }
        cells = cells.flatMap(claudeAccountCells)
        let arranged = RightKitSavedOrder.arrange(cells, by: order, id: \.id)
            .filter { !disconnected.contains($0.id) }
        notchSnapshots = arranged.filter { $0.id == host.firstID }
            + arranged.filter { $0.id != host.firstID }
    }

    public var providerSummaries: [UsageSourceSummary] {
        let summaries = orderedProviders.map { provider in
            UsageSourceSummary(kind: provider.kind, id: provider.id, name: provider.displayName,
                               glyphName: provider.glyphName,
                               account: disconnected.contains(provider.id) ? nil : provider.account(),
                               signIn: provider.signInRoute,
                               wasRefusedAccess: refusedAccess.contains(provider.id),
                               needsSignInRenewal: needsRenewal.contains(provider.id),
                               signInFailed: signInFailed.contains(provider.id),
                               usesKeychain: RightKitProfileNames.matches(provider.id, base: host.claudeID))
        }
        return RightKitSavedOrder.arrange(summaries, by: order, id: \.id)
    }

    private static let systemIntervalVisible: TimeInterval = 2
    private static let systemIntervalHidden: TimeInterval = 10
    private var systemSamplingSlow = false
    private var systemHubOpen = false

    private var systemIntervalIsSlow: Bool { systemSamplingSlow && !systemHubOpen }

    public func setSystemSamplingSlow(_ slow: Bool) {
        guard slow != systemSamplingSlow else { return }
        let before = systemIntervalIsSlow
        systemSamplingSlow = slow
        guard systemTimer != nil, systemIntervalIsSlow != before else { return }
        scheduleSystemTimer()
        if !systemIntervalIsSlow { refreshSystem() }
    }

    public func setSystemDetail(hovering: Bool? = nil, hubOpen: Bool? = nil) {
        let wasWanted = host.isDetailWanted()
        let wasSlow = systemIntervalIsSlow
        host.setDetailWanted(hovering, hubOpen)
        if let hubOpen { systemHubOpen = hubOpen }
        if systemTimer != nil, systemIntervalIsSlow != wasSlow { scheduleSystemTimer() }
        guard host.isDetailWanted(), !wasWanted else { return }
        for provider in providers
        where host.livelySystemIDs.contains(provider.id) && !disconnected.contains(provider.id) {
            _ = beginRefresh(provider)
        }
    }

    private func scheduleSystemTimer() {
        systemTimer?.invalidate()
        let interval = systemIntervalIsSlow ? Self.systemIntervalHidden : Self.systemIntervalVisible
        let systemTimer = Timer(timeInterval: interval, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.refreshSystem() }
        }
        systemTimer.tolerance = interval / 4
        RunLoop.main.add(systemTimer, forMode: .common)
        self.systemTimer = systemTimer
    }

    public func start() {
        refreshNow()

        let timer = Timer(timeInterval: refreshInterval, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.tick() }
        }
        timer.tolerance = refreshInterval / 4
        RunLoop.main.add(timer, forMode: .common)
        self.timer = timer

        scheduleSystemTimer()

        wakeObserver = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didWakeNotification, object: nil, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.refreshNow(freshness: .live) }
        }

        languageObserver = NotificationCenter.default.addObserver(
            forName: host.languageDidChange, object: nil, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.refreshNow() }
        }
    }

    public func stop() {
        timer?.invalidate()
        timer = nil
        systemTimer?.invalidate()
        systemTimer = nil
        refreshTask?.cancel()
        for id in fetches.runningKeys { cancelRefresh(providerID: id) }
        deadlineTask?.cancel()
        deadlineTask = nil
        isRefreshing = false
        if let languageObserver {
            NotificationCenter.default.removeObserver(languageObserver)
            self.languageObserver = nil
        }
        if let wakeObserver {
            NSWorkspace.shared.notificationCenter.removeObserver(wakeObserver)
            self.wakeObserver = nil
        }
    }

    private func tick() {
        let now = pollingNow()
        host.onTick(now)
        let waited = lastAttempt.map { now.timeIntervalSince($0) } ?? .greatestFiniteMagnitude
        guard RightKitRefreshCadence.shouldRefresh(
            isBusy: isBusy(),
            sinceLastAttempt: waited,
            idleInterval: idleRefreshInterval,
            busyInterval: busyRefreshInterval,
            resetDue: RightKitRefreshCadence.hasRolledOver(
                snapshots.lazy.flatMap(\.windows).compactMap(\.resetsAt), since: lastAttempt, at: now)
        ) else { return }
        refreshNow()
    }

    private func refreshNow() {
        refreshNow(freshness: freshnessWanted)
    }

    private var freshnessWanted: UsageFreshness { isBusy() ? .live : .standard }

    public func refreshNow(freshness: UsageFreshness) {
        guard !isRefreshing else {
            host.log.write(.default, "refresh skipped: one already in flight")
            return
        }
        isRefreshing = true
        lastAttempt = pollingNow()
        refreshTask = Task { [weak self] in
            await self?.refresh(freshness: freshness)
            self?.finish()
        }
        armDeadline()
    }

    public func refreshBecauseWorkFinished(providerID: String) {
        let now = pollingNow()
        let waited = lastWorkFinished[providerID].map { now.timeIntervalSince($0) }
            ?? .greatestFiniteMagnitude
        guard waited >= busyRefreshInterval else { return }
        lastWorkFinished[providerID] = now
        refresh(providerID: providerID)
    }

    public func refreshBecauseSomeoneIsLooking() {
        let waited = lastAttempt.map { pollingNow().timeIntervalSince($0) } ?? .greatestFiniteMagnitude
        guard waited >= onLookInterval else { return }
        refreshNow(freshness: asksProviderOnLook() ? .fromSource : .live)
    }

    private func armDeadline() {
        let deadline = refreshDeadline
        deadlineTask?.cancel()
        deadlineTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: UInt64(deadline * 1_000_000_000))
            guard !Task.isCancelled else { return }
            self?.abandon()
        }
    }

    private func finish() {
        deadlineTask?.cancel()
        deadlineTask = nil
        isRefreshing = false
    }

    private func abandon() {
        guard isRefreshing else { return }
        let stuck = fetches.runningKeys
        host.log.write(.error, "refresh abandoned after \(String(format: "%.0f", refreshDeadline))s; no answer from: \(stuck.joined(separator: ", "))")
        host.log.record("usage.refresh_abandoned", ["stuck": stuck.count])
        for id in stuck {
            guard let provider = providers.first(where: { $0.id == id }) else { continue }
            let error = provider.isWaitingForKeychainPrompt
                ? UsageSourceError.waitingForPrompt : UsageSourceError.timedOut
            if let stale = degraded(provider: provider, error: error) {
                publish(stale)
            } else {
                snapshots.removeAll { $0.id == id }
            }
            refreshing.remove(id)
        }
        isRefreshing = false
    }

    private func refresh(freshness: UsageFreshness) async {
        guard !Task.isCancelled else { return }
        let tasks = orderedProviders.filter { !disconnected.contains($0.id) }.map {
            beginRefresh($0, freshness: freshness)
        }
        for task in tasks { await task.value }
    }

    @discardableResult
    public func refresh(providerID: String, freshness: UsageFreshness = .live) -> Task<Void, Never>? {
        guard let provider = providers.first(where: { $0.id == providerID }),
              !disconnected.contains(providerID) else { return nil }
        if let task = fetches.task(for: providerID) { return task }
        if provider.kind == .usage { lastAttempt = pollingNow() }
        return beginRefresh(provider, freshness: freshness, holdIndicator: true)
    }

    private static let systemSlowLifetime: TimeInterval = 10
    private var systemLastRead: [String: Date] = [:]

    private func refreshSystem() {
        let now = Date()
        for provider in providers where provider.kind == .system && !disconnected.contains(provider.id) {
            let live = host.livelySystemIDs.contains(provider.id)
            if !live {
                if let last = systemLastRead[provider.id],
                   now.timeIntervalSince(last) < Self.systemSlowLifetime - 0.5 { continue }
                systemLastRead[provider.id] = now
            }
            _ = beginRefresh(provider)
        }
    }

    private func beginRefresh(_ provider: any UsageSource, freshness: UsageFreshness = .standard,
                              holdIndicator: Bool = false) -> Task<Void, Never> {
        if let task = fetches.task(for: provider.id) { return task }
        if provider.kind != .system, freshness == .fromSource { refreshing.insert(provider.id) }
        return fetches.begin(provider.id, work: { [weak self] generation in
            guard let self else { return }
            if let fresh = await self.snapshot(from: provider, generation: generation, freshness: freshness) {
                self.publish(fresh)
            } else if self.acceptsResult(from: provider, generation: generation) {
                self.snapshots.removeAll { $0.id == provider.id }
            }
            if holdIndicator, freshness == .fromSource { try? await Task.sleep(nanoseconds: 380_000_000) }
        }, ended: { [weak self] in
            self?.refreshing.remove(provider.id)
        })
    }

    private func cancelRefresh(providerID: String) {
        fetches.cancel(providerID)
        refreshing.remove(providerID)
    }

    private func publish(_ snapshot: UsageSnapshot) {
        guard !disconnected.contains(snapshot.id) else { return }
        let renamed = named(snapshot)
        if snapshots.first(where: { $0.id == renamed.id }) == renamed { return }
        var current = Dictionary(uniqueKeysWithValues: snapshots.map { ($0.id, $0) })
        current[snapshot.id] = renamed
        snapshots = orderedProviders.compactMap { disconnected.contains($0.id) ? nil : current[$0.id] }
    }

    public func signOut(providerID: String) {
        guard let provider = providers.first(where: { $0.id == providerID }) else { return }
        cancelRefresh(providerID: providerID)
        refusedAccess.remove(providerID)
        signInFailed.remove(providerID)
        snapshots.removeAll { $0.id == providerID }
        lastGood.removeValue(forKey: providerID)
        fetchedAccount.removeValue(forKey: providerID)
        archive.forget(providerID)

        Task { await provider.signOut() }
    }

    public func accountSwitched(providerID: String) {
        guard providers.contains(where: { $0.id == providerID }) else { return }
        cancelRefresh(providerID: providerID)
        snapshots.removeAll { $0.id == providerID }
        lastGood.removeValue(forKey: providerID)
        fetchedAccount.removeValue(forKey: providerID)
        archive.save(lastGood)
        refresh(providerID: providerID, freshness: .fromSource)
    }

    /// The signed-in account behind `reader` changed: what it kept of the old one is dropped before the
    /// store forgets its readings and asks again.
    public func claudeAccountSwitched(_ reader: ClaudeUsageReader) async {
        await reader.forgetAccountState()
        accountSwitched(providerID: reader.id)
    }

    @discardableResult
    public func signIn(providerID: String) -> Bool {
        guard let provider = providers.first(where: { $0.id == providerID }) else { return false }

        if provider.account() != nil {
            refresh(providerID: providerID)
            return true
        }

        return openAccountSource(providerID: providerID)
    }

    public func reauthorize(providerID: String) {
        providers.first { $0.id == providerID }?.forgetCachedCredential()
        refresh(providerID: providerID)
    }

    private func openAccountSource(providerID: String) -> Bool {
        guard let provider = providers.first(where: { $0.id == providerID }) else { return false }

        switch provider.signInRoute {
        case .modal:
            provider.presentSignIn()
            return true
        case .openApp(let bundleID, _):
            guard let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundleID)
            else { return false }
            NSWorkspace.shared.openApplication(at: url, configuration: .init())
            return true
        case .guidance:
            return false
        case .command(let command, _, let install):
            if let install, !host.isCommandInstalled(command) {
                NSWorkspace.shared.open(install)
            } else {
                signInFailed.remove(providerID)
                host.runInTerminal(command) { [weak self] opened in
                    if !opened { self?.signInFailed.insert(providerID) }
                }
            }
            return true
        }
    }

    private func snapshot(from provider: any UsageSource, generation: Int,
                          freshness: UsageFreshness) async -> UsageSnapshot? {
        guard acceptsResult(from: provider, generation: generation) else { return nil }
        let reader = provider as? ClaudeUsageReader
        let accountBefore = reader?.trackedAccountID()
        do {
            var fresh = try await provider.fetchSnapshot(freshness: freshness)
            guard acceptsResult(from: provider, generation: generation) else { return nil }
            if let accountBefore, reader?.trackedAccountID() != accountBefore {
                return snapshots.first { $0.id == provider.id }
            }
            let readAt = fresh.readAt ?? Date()
            if provider.kind == .usage { fresh.readAt = readAt }
            fresh.lastError = nil
            let source = reader.map { $0.lastReadingWasDesktop ? 1 : 2 } ?? 0
            logRead(providerID: provider.id, event: "usage.read_ok",
                    counts: ["source": source, "windows": fresh.windows.count], readAt: Date())
            var noReading = false
            if let reader, let accountBefore {
                fetchedAccount[provider.id] = accountBefore
                noReading = fresh.windows.isEmpty
                if let book = claudeAccountBook, case .ok = fresh.status {
                    let email = accountBefore == reader.profile.accountID() ? reader.profile.signedInAddress() : nil
                    book.record(id: accountBefore, email: email, plan: fresh.plan, windows: fresh.windows)
                }
            }
            if noReading {
                lastGood[provider.id] = nil
                archive.save(lastGood)
            } else if provider.kind == .usage {
                lastGood[provider.id] = (fresh, readAt)
                archive.save(lastGood)
            }
            refusedAccess.remove(provider.id)
            needsRenewal.remove(provider.id)
            host.log.write(.debug, "\(provider.id): \(fresh.windows.count) window(s)")
            return fresh
        } catch {
            guard acceptsResult(from: provider, generation: generation) else { return nil }
            host.log.write(.error, "\(provider.id) failed: \(String(describing: error))")
            let failure: Int
            if let known = error as? UsageSourceError {
                switch known {
                case .needsAuth: failure = 1
                case .accessDenied: failure = 2
                case .credentialExpired: failure = 3
                case .rateLimited: failure = 4
                default: failure = 5
                }
            } else {
                failure = 6
            }
            logRead(providerID: provider.id, event: "usage.read_failed", counts: ["class": failure], readAt: Date())
            if case UsageSourceError.credentialExpired = error {
                needsRenewal.insert(provider.id)
            }
            return degraded(provider: provider, error: error)
        }
    }

    private var readLogged: [String: (at: Date, counts: [String: Int])] = [:]

    private func logRead(providerID: String, event: String, counts: [String: Int], readAt: Date) {
        let key = "\(providerID)|\(event)"
        if let last = readLogged[key], last.counts == counts, readAt.timeIntervalSince(last.at) < 600 {
            return
        }
        readLogged[key] = (readAt, counts)
        host.log.record(event, counts)
    }

    private func acceptsResult(from provider: any UsageSource, generation: Int) -> Bool {
        !Task.isCancelled && !disconnected.contains(provider.id)
            && fetches.isCurrent(generation, for: provider.id)
    }

    private func degraded(provider: any UsageSource, error: Error) -> UsageSnapshot? {
        if !provider.isVisibleWhenAbsent {
            lastGood[provider.id] = nil
            archive.save(lastGood)
            return nil
        }

        let status = self.status(for: error)

        if case .accessDenied = status {
            refusedAccess.insert(provider.id)
        } else {
            refusedAccess.remove(provider.id)
        }

        let stopped = (provider as? ClaudeUsageReader)?.stoppedNotice

        if Self.supersedesHistory(status) {
            lastGood[provider.id] = nil
            archive.save(lastGood)
            var empty = Self.placeholder(provider)
            empty.status = status
            empty.lastError = failureNote(error)
            empty.notice = stopped
            return empty
        }

        guard let previous = lastGood[provider.id] else {
            var empty = Self.placeholder(provider)
            empty.status = status
            empty.lastError = failureNote(error)
            empty.notice = stopped
            return empty
        }

        let age = Date().timeIntervalSince(previous.fetchedAt)
        var snapshot = previous.snapshot
        snapshot.status = age > staleAfter ? .stale(since: previous.fetchedAt) : previous.snapshot.status
        snapshot.readAt = previous.fetchedAt
        snapshot.lastError = failureNote(error)
        if let stopped { snapshot.notice = stopped }
        return snapshot
    }

    private func failureNote(_ error: Error) -> String? {
        switch error {
        case UsageSourceError.nothingMetered:
            return nil
        case UsageSourceError.needsAuth, UsageSourceError.credentialExpired:
            return host.failure(.signInNeeded)
        case UsageSourceError.signedOutByOwner:
            return host.failure(.signedOut)
        case UsageSourceError.accessDenied:
            return host.failure(.accessDenied)
        case UsageSourceError.rateLimited:
            return host.failure(.rateLimited)
        case UsageSourceError.timedOut:
            return host.failure(.noResponse)
        case UsageSourceError.waitingForPrompt:
            return host.failure(.waitingForPrompt)
        case UsageSourceError.badResponse, UsageSourceError.apiError:
            return host.failure(.unexpectedResponse)
        case let urlError as URLError:
            return host.failure(urlError.code == .timedOut ? .noResponse : .offline)
        default:
            return host.failure(.other)
        }
    }

    private static func supersedesHistory(_ status: UsageStatus) -> Bool {
        switch status {
        case .needsAuth, .unsupported: return true
        case .accessDenied:            return false
        case .signedOutByOwner:        return false
        case .ok, .stale, .error:      return false
        }
    }

    private func status(for error: Error) -> UsageStatus {
        switch error {
        case UsageSourceError.needsAuth:
            return .needsAuth
        case UsageSourceError.credentialExpired:
            return .stale(since: Date())
        case UsageSourceError.rateLimited:
            return .stale(since: Date())
        case UsageSourceError.signedOutByOwner:
            return .signedOutByOwner
        case UsageSourceError.accessDenied:
            return .accessDenied
        case UsageSourceError.timedOut:
            return .error(host.failure(.noResponse))
        case UsageSourceError.waitingForPrompt:
            return .error(host.failure(.waitingForPrompt))
        case UsageSourceError.nothingMetered(let why):
            return .unsupported(why)
        case UsageSourceError.badResponse(let code):
            return .error(host.failure(.httpStatus(code)))
        case UsageSourceError.apiError(let name):
            return .error(name)
        default:
            return .error((error as NSError).localizedDescription)
        }
    }

    /// The empty reading of a source that was not read yet.
    public static func placeholder(_ provider: any UsageSource) -> UsageSnapshot {
        UsageSnapshot(
            id: provider.id,
            displayName: provider.displayName,
            glyphName: provider.glyphName,
            fidelity: .official,
            status: .stale(since: .distantPast),
            windows: [],
            kind: provider.kind
        )
    }
}
#endif
