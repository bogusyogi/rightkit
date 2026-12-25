#if os(macOS)
import AppKit
import Foundation
import RightKitAgentSessions
import RightKitCredentials
import RightKitHTTP

/// What a host supplies to `ClaudeUsageReader`.
public struct ClaudeUsageHost: Sendable {
    public let id: String
    public let displayName: String
    public let glyphName: String
    public let signInRoute: UsageSignInRoute
    /// Where the sign-in lives, as the account row shows it.
    public let sourceName: String
    public let manageURL: URL?
    /// Claude Desktop's data folder.
    public let desktopFolder: URL
    public let keychainQueueLabel: String
    /// Whether the user agreed to read a refused keychain item through the security tool.
    public let rescueAgreed: @Sendable () -> Bool
    /// How many Claude Code sign-ins this computer has.
    public let loginCount: @Sendable () -> Int
    /// Keeps the time before which the usage endpoint is not asked again.
    public let archive: UsageArchive
    public let health: UsageSourceHealth
    /// The notice for sources that stopped parsing, if any.
    public let stoppedNotice: @Sendable () -> String?
    public let wording: @Sendable () -> ClaudeUsageWording
    public let log: UsageLog

    public init(id: String, displayName: String, glyphName: String, signInRoute: UsageSignInRoute,
                sourceName: String, manageURL: URL?, desktopFolder: URL, keychainQueueLabel: String,
                rescueAgreed: @escaping @Sendable () -> Bool, loginCount: @escaping @Sendable () -> Int,
                archive: UsageArchive, health: UsageSourceHealth,
                stoppedNotice: @escaping @Sendable () -> String?,
                wording: @escaping @Sendable () -> ClaudeUsageWording, log: UsageLog) {
        self.id = id
        self.displayName = displayName
        self.glyphName = glyphName
        self.signInRoute = signInRoute
        self.sourceName = sourceName
        self.manageURL = manageURL
        self.desktopFolder = desktopFolder
        self.keychainQueueLabel = keychainQueueLabel
        self.rescueAgreed = rescueAgreed
        self.loginCount = loginCount
        self.archive = archive
        self.health = health
        self.stoppedNotice = stoppedNotice
        self.wording = wording
        self.log = log
    }
}

/// Reads one Claude Code sign-in's usage: Claude Desktop's cache first, then `claude /usage`, then the usage
/// endpoint with the sign-in from the keychain.
public actor ClaudeUsageReader: UsageSource {
    public nonisolated let profile: RightKitClaudeProfile
    private nonisolated let host: ClaudeUsageHost
    private nonisolated let keychain: ClaudeCodeKeychain

    private let endpoint = URL(string: "https://api.anthropic.com/api/oauth/usage?cedar_ember=1")!
    private let session = URLSession.shared
    private var credentials: ClaudeCodeCredential?
    private var retryNoEarlierThan: Date?
    private var consecutiveRateLimits = 0

    private nonisolated let keychainQueue: DispatchQueue

    private nonisolated let cli: ClaudeUsageCommand?
    private nonisolated let desktopCache: ClaudeDesktopUsageCache
    private let desktopFreshness: TimeInterval = 30 * 60
    private var lastTrackedAccount: String?
    private var lastDesktopReading: ClaudeDesktopUsageCache.Reading?
    private var lastDesktopOnlyReading: ClaudeDesktopUsageCache.Reading?
    private var lastDesktopMiss: Date?

    private let desktopRescanInterval: TimeInterval = 45

    private struct LoginMismatch {
        var loginPlan: String?
        var config: String
        var at: Date
    }
    private var loginMismatch: LoginMismatch?

    private nonisolated let readingOrigin = ReadingOrigin()
    private final class ReadingOrigin: @unchecked Sendable {
        private let lock = NSLock()
        private var desktop = false
        private var otherAccount = false
        func set(desktop: Bool, otherAccount: Bool = false) {
            lock.lock(); defer { lock.unlock() }
            self.desktop = desktop
            self.otherAccount = otherAccount
        }
        var current: (desktop: Bool, otherAccount: Bool) {
            lock.lock(); defer { lock.unlock() }
            return (desktop, otherAccount)
        }
    }

    private let cliRefreshInterval: TimeInterval = 5 * 60
    private let liveCLIRefreshInterval: TimeInterval = 90
    private var lastCLIWindows: (windows: [UsageLimitWindow], at: Date)?
    private var lastCLIPlan: String?
    private var lastCLIFailure: Date?

    /// - Parameter cli: the command line to ask; nil when it is not installed.
    public init(profile: RightKitClaudeProfile, host: ClaudeUsageHost, cli: ClaudeUsageCommand?) {
        self.profile = profile
        self.host = host
        self.cli = cli
        self.desktopCache = ClaudeDesktopUsageCache(
            directory: host.desktopFolder.appendingPathComponent("Cache/Cache_Data", isDirectory: true),
            log: { host.log.write(.debug, $0) },
            note: { $0 ? host.health.noteSuccess(.desktopCache) : host.health.noteFailure(.desktopCache) })
        self.keychainQueue = DispatchQueue(label: host.keychainQueueLabel, qos: .utility)
        self.keychain = ClaudeCodeKeychain(services: profile.keychainServices, refusals: .standard,
                                           rescueAgreed: host.rescueAgreed, log: host.log)
        self.retryNoEarlierThan = host.archive.loadBackoffUntil(providerID: host.id)
    }

    public nonisolated var id: String { host.id }

    public nonisolated var displayName: String { host.displayName }

    public nonisolated var glyphName: String { host.glyphName }

    public nonisolated var signInRoute: UsageSignInRoute { host.signInRoute }

    private let backoffSlack: TimeInterval = 1

    private nonisolated static func shouldHoldOff(until: Date?, slack: TimeInterval,
                                                  now: Date = Date()) -> Bool {
        guard let until else { return false }
        return until.timeIntervalSince(now) > slack
    }

    /// Drops what was read for the account before a switch.
    public func forgetAccountState() {
        lastTrackedAccount = nil
        lastDesktopReading = nil
        lastDesktopOnlyReading = nil
        lastDesktopMiss = nil
        lastCLIWindows = nil
        lastCLIPlan = nil
        lastCLIFailure = nil
        loginMismatch = nil
    }

    public func fetchSnapshot() async throws -> UsageSnapshot {
        try await fetchSnapshot(freshness: .standard)
    }

    public func fetchSnapshot(freshness: UsageFreshness) async throws -> UsageSnapshot {
        var snapshot = try await readSnapshot(freshness: freshness)
        if let stopped = host.stoppedNotice() {
            snapshot.notice = [snapshot.notice, stopped].compactMap { $0 }.joined(separator: " ")
        }
        return snapshot
    }

    private func readSnapshot(freshness: UsageFreshness) async throws -> UsageSnapshot {
        let desktopAccount = profile.slug == nil ? Self.desktopAccount(in: host.desktopFolder) : nil
        let tracked = desktopAccount ?? profile.accountID()
        if let lastTrackedAccount, lastTrackedAccount != tracked { forgetAccountState() }
        lastTrackedAccount = tracked
        if let desktopAccount, desktopAccount != profile.accountID() {
            return await desktopOnlySnapshot(account: desktopAccount, freshness: freshness)
        }
        let cliAllowance: TimeInterval
        switch freshness {
        case .standard:
            cliAllowance = cliRefreshInterval
        case .live:
            cliAllowance = liveCLIRefreshInterval
        case .fromSource:
            cliAllowance = 0
        }
        if keychain.isRefused {
            throw UsageSourceError.accessDenied
        }
        if keychain.isAskingAgain {
            let held = await desktopReading()
            let asked = try await fetchFromKeychain()
            return vettedKeychain(asked, desktop: held, now: Date())
        }
        let desktop = await desktopReading(fromSource: freshness == .fromSource)
        let now = Date()
        let resets = desktop?.resets?.credits(at: now)
        let showable = isShowable(desktop, at: now, within: desktopFreshness)
        if let desktop, showable {
            readingOrigin.set(desktop: true)
            var shown = snapshot(windows: rows(of: desktop), plan: profile.organizationPlan(),
                                 resetCredits: resets, source: "Claude Desktop", readAt: desktop.capturedAt)
            shown.notice = currentMismatchNotice()
            return shown
        }
        if let mismatch = loginMismatch {
            let canReprobe = Self.cliEstimateApplies(profile: profile, loginCount: host.loginCount())
                && cli != nil
            if mismatch.config != configStamp() {
                loginMismatch = nil
            } else if !canReprobe || now.timeIntervalSince(mismatch.at) < cliRefreshInterval {
                return mismatchSnapshot(desktop: desktop, resets: resets, now: now)
            }
        }
        if Self.cliEstimateApplies(profile: profile, loginCount: host.loginCount()),
           let windows = await cliWindows(reusableFor: cliAllowance) {
            let loginPlan = lastCLIPlan ?? credentials?.subscriptionType
            switch loginVerdict(windows: windows, loginPlan: loginPlan, desktop: desktop, now: now) {
            case .different:
                recordMismatch(loginPlan: loginPlan, now: now)
                return mismatchSnapshot(desktop: desktop, resets: resets, now: now)
            case .unknown where loginMismatch != nil:
                loginMismatch?.at = now
                return mismatchSnapshot(desktop: desktop, resets: resets, now: now)
            case .same, .unknown:
                loginMismatch = nil
            }
            readingOrigin.set(desktop: false)
            return snapshot(windows: windows, plan: lastCLIPlan, resetCredits: resets,
                            source: "Claude CLI", readAt: lastCLIWindows?.at)
        }
        if loginMismatch != nil {
            loginMismatch?.at = now
            return mismatchSnapshot(desktop: desktop, resets: resets, now: now)
        }
        do {
            let result = try await fetchFromKeychain()
            return vettedKeychain(result, desktop: desktop, now: now)
        } catch {
            if let desktop, UsageLimitWindow.hasLive(rows(of: desktop), at: now) {
                readingOrigin.set(desktop: true)
                var aged = snapshot(windows: markingExpired(rows(of: desktop), at: now),
                                    plan: profile.organizationPlan(),
                                    resetCredits: resets, source: "Claude Desktop", readAt: desktop.capturedAt)
                aged.status = .stale(since: desktop.capturedAt)
                aged.notice = currentMismatchNotice()
                return aged
            }
            throw error
        }
    }

    enum LoginVerdict: Equatable { case same, different, unknown }

    private func loginVerdict(windows: [UsageLimitWindow], loginPlan: String?,
                              desktop: ClaudeDesktopUsageCache.Reading?, now: Date) -> LoginVerdict {
        let byWeek = Self.weeklyVerdict(windows, desktop: desktop.map(rows(of:)), now: now)
        if byWeek != .unknown { return byWeek }
        return Self.planVerdict(config: profile.organizationPlan(), login: loginPlan)
    }

    nonisolated static func weeklyVerdict(_ windows: [UsageLimitWindow], desktop: [UsageLimitWindow]?,
                                          now: Date,
                                          tolerance: TimeInterval = 10 * 60) -> LoginVerdict {
        guard let reference = desktop?.first(where: { $0.id == "weekly_all" })?.resetsAt,
              reference > now
        else { return .unknown }
        let weeks = windows.filter { $0.id.hasPrefix("weekly_") }
        guard !weeks.isEmpty else { return .unknown }
        func agrees(_ week: UsageLimitWindow) -> Bool {
            guard let resetsAt = week.resetsAt else { return false }
            return abs(resetsAt.timeIntervalSince(reference)) <= tolerance
        }
        if let all = weeks.first(where: { $0.id == "weekly_all" }) {
            return all.resetsAt == nil ? .unknown : (agrees(all) ? .same : .different)
        }
        return weeks.contains(where: agrees) ? .same : .different
    }

    enum PlanFamily: Equatable { case free, pro, max, team, enterprise }

    nonisolated static func planFamily(_ raw: String?) -> PlanFamily? {
        guard let raw else { return nil }
        let words = raw.lowercased().split { !$0.isLetter && !$0.isNumber }.map(String.init)
        if words.contains("enterprise") { return .enterprise }
        if words.contains("team") { return .team }
        if words.contains("max") { return .max }
        if words.contains("pro") { return .pro }
        if words.contains("free") { return .free }
        return nil
    }

    nonisolated static func planVerdict(config: String?, login: String?) -> LoginVerdict {
        guard let a = planFamily(config), let b = planFamily(login) else { return .unknown }
        return a == b ? .same : .different
    }

    private func configStamp() -> String {
        "\(profile.organizationID() ?? "")|\(profile.organizationPlan() ?? "")"
    }

    private func recordMismatch(loginPlan: String?, now: Date) {
        loginMismatch = LoginMismatch(loginPlan: loginPlan ?? loginMismatch?.loginPlan,
                                      config: configStamp(), at: now)
    }

    private func currentMismatchNotice() -> String? {
        guard let mismatch = loginMismatch else { return nil }
        let login = Self.planName(mismatch.loginPlan)
        let desktop = Self.planName(profile.organizationPlan())
        return host.wording().otherLogin(login, desktop)
    }

    private func mismatchSnapshot(desktop: ClaudeDesktopUsageCache.Reading?,
                                  resets: UsageResetCredits?, now: Date) -> UsageSnapshot {
        readingOrigin.set(desktop: true)
        let notice = currentMismatchNotice()
        let held = desktop ?? lastDesktopReading
        guard let held, UsageLimitWindow.hasLive(rows(of: held), at: now) else {
            var none = UsageSnapshot(id: id, displayName: displayName, glyphName: glyphName,
                                     fidelity: .official,
                                     status: .unsupported((notice.map { $0 + " " } ?? "")
                                         + host.wording().noDesktopFigures),
                                     windows: [])
            none.notice = notice
            return none
        }
        var result = snapshot(windows: markingExpired(rows(of: held), at: now),
                              plan: profile.organizationPlan(),
                              resetCredits: resets ?? held.resets?.credits(at: now),
                              source: "Claude Desktop", readAt: held.capturedAt)
        if UsageLimitWindow.hasExpired(rows(of: held), at: now) || !held.isFresh(at: now, within: desktopFreshness) {
            result.status = .stale(since: held.capturedAt)
        }
        result.notice = notice
        return result
    }

    private func vettedKeychain(_ result: UsageSnapshot,
                                desktop: ClaudeDesktopUsageCache.Reading?,
                                now: Date) -> UsageSnapshot {
        let resets = desktop?.resets?.credits(at: now)
        let loginPlan = credentials?.subscriptionType
        switch loginVerdict(windows: result.windows, loginPlan: loginPlan, desktop: desktop, now: now) {
        case .different:
            recordMismatch(loginPlan: loginPlan, now: now)
            return mismatchSnapshot(desktop: desktop, resets: resets, now: now)
        case .unknown where loginMismatch != nil:
            loginMismatch?.at = now
            return mismatchSnapshot(desktop: desktop, resets: resets, now: now)
        case .same, .unknown:
            loginMismatch = nil
        }
        readingOrigin.set(desktop: false)
        var shown = result
        if shown.resetCredits == nil { shown.resetCredits = resets }
        return shown
    }

    private func isShowable(_ reading: ClaudeDesktopUsageCache.Reading?,
                            at now: Date, within freshness: TimeInterval) -> Bool {
        guard let reading else { return false }
        return reading.isFresh(at: now, within: freshness)
            && !UsageLimitWindow.hasExpired(rows(of: reading), at: now)
    }

    private nonisolated static func cliEstimateApplies(profile: RightKitClaudeProfile, loginCount: Int) -> Bool {
        profile.isManaged || (profile.slug == nil && loginCount <= 1)
    }

    private func fetchFromKeychain() async throws -> UsageSnapshot {
        if Self.shouldHoldOff(until: retryNoEarlierThan, slack: backoffSlack),
           let retryNoEarlierThan {
            let remaining = retryNoEarlierThan.timeIntervalSinceNow
            host.log.write(.debug, "skipping fetch, backing off for \(Self.whole(remaining))s")
            throw UsageSourceError.rateLimited(retryAfter: remaining)
        }
        do {
            let snapshot = try await fetch(retryingOnUnauthorized: true)
            retryNoEarlierThan = nil
            consecutiveRateLimits = 0
            host.archive.saveBackoffUntil(nil, providerID: id)
            return snapshot
        } catch UsageSourceError.needsAuth {
            credentials = nil
            throw UsageSourceError.needsAuth
        } catch UsageSourceError.credentialExpired {
            credentials = nil
            throw UsageSourceError.credentialExpired
        } catch let error as UsageSourceError {
            if case .rateLimited(let retryAfter) = error {
                consecutiveRateLimits += 1
                retryNoEarlierThan = Date().addingTimeInterval(retryAfter)
                host.archive.saveBackoffUntil(retryNoEarlierThan, providerID: id)
                host.log.write(.default, "rate limited (\(self.consecutiveRateLimits)x), next attempt in \(Self.whole(retryAfter))s")
                host.log.record("usage.rate_limited",
                                ["streak": consecutiveRateLimits, "retry_seconds": retryAfter.isFinite ? Int(min(max(retryAfter, 0), 86_400)) : 0])
            }
            throw error
        }
    }

    private func snapshot(windows: [UsageLimitWindow], plan: String? = nil,
                          resetCredits: UsageResetCredits? = nil,
                          source: String, readAt: Date? = nil) -> UsageSnapshot {
        var snapshot = UsageSnapshot(
            id: id,
            displayName: displayName,
            glyphName: glyphName,
            fidelity: .official,
            status: .ok,
            windows: withRenewalRow(windows),
            headlineID: ClaudeUsageResponse.headlineID(for: windows),
            weeklyID: "weekly_all",
            plan: Self.planName(plan),
            resetCredits: resetCredits
        )
        snapshot.readSource = source
        snapshot.readAt = readAt
        return snapshot
    }

    private func withRenewalRow(_ windows: [UsageLimitWindow]) -> [UsageLimitWindow] {
        guard !windows.isEmpty else { return windows }
        let words = host.wording()
        return windows + [UsageLimitWindow(id: "plan-renewal", label: words.planRenewal,
                                           detail: words.planRenewalDetail)]
    }

    nonisolated static func planName(_ raw: String?) -> String? {
        guard let plan = raw?.nonEmptyPlan else { return nil }
        guard plan.allSatisfy(\.isLowercase) else { return plan }
        return plan.prefix(1).uppercased() + plan.dropFirst()
    }

    private func desktopReading(fromSource: Bool = false) async -> ClaudeDesktopUsageCache.Reading? {
        let desktopCache = self.desktopCache
        let now = Date()
        if let lastDesktopMiss, now.timeIntervalSince(lastDesktopMiss) < desktopRescanInterval {
            return lastDesktopReading
        }
        guard let organization = profile.organizationID() else {
            lastDesktopMiss = now
            return nil
        }

        let reading = await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .utility).async {
                continuation.resume(returning: desktopCache.read(organization: organization,
                                                                 fromSource: fromSource))
            }
        }
        guard let reading else {
            lastDesktopMiss = now
            return nil
        }

        lastDesktopMiss = isShowable(reading, at: now, within: desktopFreshness) ? nil : now
        lastDesktopReading = reading
        host.log.write(.debug, "\(self.id): read \(rows(of: reading).count) windows from the claude desktop cache entry \(reading.entry.lastPathComponent)")
        return reading
    }

    /// The account signed in to Claude Desktop, while it runs.
    private nonisolated static func desktopAccount(in folder: URL) -> String? {
        guard !NSRunningApplication.runningApplications(
            withBundleIdentifier: "com.anthropic.claudefordesktop").isEmpty
        else { return nil }
        return RightKitClaudeAccountWatcher.account(at: folder.appendingPathComponent("config.json"))
    }

    /// The account this reader's figures belong to now.
    public nonisolated func trackedAccountID() -> String? {
        Self.trackedAccountID(profile: profile, desktopFolder: host.desktopFolder)
    }

    /// The host's notice for sources that stopped parsing, if any.
    public nonisolated var stoppedNotice: String? { host.stoppedNotice() }

    /// The account whose usage `profile` shows: Claude Desktop's for the default profile, else its own.
    public nonisolated static func trackedAccountID(profile: RightKitClaudeProfile, desktopFolder: URL) -> String? {
        (profile.slug == nil ? desktopAccount(in: desktopFolder) : nil) ?? profile.accountID()
    }

    private func desktopOnlySnapshot(account: String,
                                     freshness: UsageFreshness) async -> UsageSnapshot {
        let none = UsageSnapshot(id: id, displayName: displayName, glyphName: glyphName,
                                 fidelity: .official, status: .stale(since: .distantPast),
                                 windows: [])
        readingOrigin.set(desktop: true, otherAccount: true)
        let desktopCache = self.desktopCache
        let organizations = RightKitClaudeDesktopSessionFiles.organizations(account: account, in: host.desktopFolder)
        guard !organizations.isEmpty else { return none }
        let fromSource = freshness == .fromSource
        let reading: ClaudeDesktopUsageCache.Reading? = await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .utility).async {
                let newest = organizations
                    .compactMap { desktopCache.read(organization: $0, fromSource: fromSource) }
                    .max { $0.capturedAt < $1.capturedAt }
                continuation.resume(returning: newest)
            }
        }
        let now = Date()
        let held = [reading, lastDesktopOnlyReading].compactMap { $0 }
            .max { $0.capturedAt < $1.capturedAt }
        lastDesktopOnlyReading = held
        guard let held else { return none }
        let expired = UsageLimitWindow.hasExpired(rows(of: held), at: now)
        var result = snapshot(windows: markingExpired(rows(of: held), at: now), plan: nil,
                              resetCredits: held.resets?.credits(at: now),
                              source: "Claude Desktop", readAt: held.capturedAt)
        if expired || !held.isFresh(at: now, within: desktopFreshness) {
            result.status = .stale(since: held.capturedAt)
        }
        return result
    }

    private func cliWindows(reusableFor reuseInterval: TimeInterval) async -> [UsageLimitWindow]? {
        guard let cli else { return nil }
        let now = Date()

        if let last = lastCLIWindows,
           now.timeIntervalSince(last.at) < reuseInterval,
           !UsageLimitWindow.hasExpired(last.windows, at: now) {
            return last.windows
        }
        if let lastCLIFailure, now.timeIntervalSince(lastCLIFailure) < cliRefreshInterval {
            return nil
        }

        do {
            let reading = try await cli.read(profile: profile, now: now, wording: host.wording(), health: host.health)
            lastCLIWindows = (reading.windows, now)
            lastCLIPlan = reading.plan
            lastCLIFailure = nil
            host.log.write(.debug, "\(self.id): read \(reading.windows.count) windows from claude /usage")
            return reading.windows
        } catch {
            host.log.write(.debug, "\(self.id): claude /usage did not answer, falling back to the token")
            if case UsageSourceError.needsAuth = error {
                lastCLIFailure = now
            }
            return nil
        }
    }

    private func fetch(retryingOnUnauthorized: Bool) async throws -> UsageSnapshot {
        let token = try await currentToken()

        var request = URLRequest(url: endpoint)
        request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        request.setValue("oauth-2025-04-20", forHTTPHeaderField: "anthropic-beta")
        request.timeoutInterval = 15

        host.log.write(.debug, "GET /api/oauth/usage")
        let (data, response) = try await session.data(for: request)
        let status = (response as? HTTPURLResponse)?.statusCode ?? 0
        host.log.write(.debug, "usage endpoint answered \(status)")

        if status == 401 || status == 403 {
            keychain.forgetCached()
            credentials = nil
            if retryingOnUnauthorized {
                return try await fetch(retryingOnUnauthorized: false)
            }
            throw UsageSourceError.needsAuth
        }
        if status == 429 {
            throw UsageSourceError.rateLimited(
                retryAfter: RightKitRetryAfter.backoff(
                    attempt: consecutiveRateLimits,
                    retryAfter: RightKitRetryAfter.seconds(
                        (response as? HTTPURLResponse)?.value(forHTTPHeaderField: "Retry-After"))
                )
            )
        }
        guard (200..<300).contains(status) else {
            throw UsageSourceError.badResponse(status: status)
        }

        let payload: ClaudeUsageResponse
        do {
            payload = try ClaudeUsageResponse.decoder.decode(ClaudeUsageResponse.self, from: data)
        } catch {
            host.health.noteFailure(.oauth)
            throw error
        }
        if payload.recognised {
            host.health.noteSuccess(.oauth)
        } else {
            host.health.noteFailure(.oauth)
        }
        let windows = payload.limitWindows(host.wording())
        guard !windows.isEmpty else {
            host.log.write(.default, "claude usage endpoint answered with no limit windows")
            throw UsageSourceError.nothingMetered(host.wording().nothingMetered)
        }
        return snapshot(windows: windows, plan: credentials?.subscriptionType,
                        resetCredits: payload.cedarEmber?.credits(at: Date()), source: "Anthropic")
    }

    private func currentToken() async throws -> String {
        if let credentials, !credentials.isExpired {
            return credentials.accessToken
        }
        let keychain = self.keychain
        let queue = keychainQueue
        let fresh = try await withCheckedThrowingContinuation { (waiting: CheckedContinuation<ClaudeCodeCredential, Error>) in
            queue.async { waiting.resume(with: Result { try keychain.load() }) }
        }
        host.log.write(.debug, "\(self.id): read keychain token, expires \(fresh.expiresAt)")
        guard !fresh.isExpired else { throw UsageSourceError.credentialExpired }
        credentials = fresh
        return fresh.accessToken
    }

    public nonisolated func forgetCachedCredential() { keychain.askAgain() }

    public nonisolated var isWaitingForKeychainPrompt: Bool { keychain.isWaitingForPrompt }

    public nonisolated var lastReadingWasDesktop: Bool { readingOrigin.current.desktop }

    public nonisolated func account() -> UsageAccount? {
        let origin = readingOrigin.current
        if origin.desktop {
            return UsageAccount(
                label: origin.otherAccount ? nil : profile.signedInAddress(),
                plan: origin.otherAccount ? nil : Self.planName(profile.organizationPlan()),
                source: "Claude Desktop",
                manageURL: host.manageURL
            )
        }

        if cli != nil {
            guard let address = profile.signedInAddress() else { return nil }
            return UsageAccount(
                label: address,
                plan: nil,
                source: host.sourceName,
                manageURL: host.manageURL
            )
        }

        // Asked on the main actor: the answer is the last reading, and a missing or expired one is read
        // on the keychain queue for the next ask.
        let held = keychain.held
        if held?.isExpired != false, !(keychain.isWaitingForPrompt || keychain.isAskingAgain) {
            keychainQueue.async { [keychain] in _ = try? keychain.load() }
        }
        guard let credentials = held else { return nil }
        return UsageAccount(
            label: profile.signedInAddress(),
            plan: credentials.subscriptionType,
            source: host.sourceName,
            manageURL: host.manageURL
        )
    }

    private nonisolated func rows(of reading: ClaudeDesktopUsageCache.Reading) -> [UsageLimitWindow] {
        reading.response.limitWindows(host.wording())
    }

    private func markingExpired(_ windows: [UsageLimitWindow], at now: Date) -> [UsageLimitWindow] {
        UsageLimitWindow.markingExpired(windows, at: now, noReading: host.wording().noReading)
    }

    private nonisolated static func whole(_ seconds: TimeInterval) -> String { String(format: "%.0f", seconds) }
}
#endif
