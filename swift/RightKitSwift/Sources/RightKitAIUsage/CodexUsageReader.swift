#if os(macOS)
import Foundation
import RightKitAgentSessions
import RightKitHTTP

/// The words a host puts on Codex's readings. Read again for every reading, so a changed language applies.
public struct CodexUsageWording: Sendable {
    public let row: @Sendable (CodexUsagePayload.Length) -> String
    public let group: @Sendable (CodexUsagePayload.Group) -> String
    public let credits: String
    public let availableCredits: String
    public let balance: @Sendable (CodexUsagePayload.Balance) -> String?
    public let planActiveUntil: String
    public let date: @Sendable (Date) -> String
    public let nothingMetered: String

    public init(row: @escaping @Sendable (CodexUsagePayload.Length) -> String,
                group: @escaping @Sendable (CodexUsagePayload.Group) -> String,
                credits: String, availableCredits: String,
                balance: @escaping @Sendable (CodexUsagePayload.Balance) -> String?,
                planActiveUntil: String, date: @escaping @Sendable (Date) -> String, nothingMetered: String) {
        self.row = row
        self.group = group
        self.credits = credits
        self.availableCredits = availableCredits
        self.balance = balance
        self.planActiveUntil = planActiveUntil
        self.date = date
        self.nothingMetered = nothingMetered
    }
}

/// Reads one Codex sign-in's usage and reset credits.
public actor CodexUsageReader: UsageSource {
    public nonisolated let id: String
    public nonisolated let displayName: String
    public nonisolated let glyphName: String
    public nonisolated let signInRoute: UsageSignInRoute

    private let session = URLSession.shared
    private nonisolated let authURL: URL
    private nonisolated let sourceName: String
    private nonisolated let manageURL: URL?
    private let archive: UsageArchive
    private let showsExtras: @Sendable () -> Bool
    private let wording: @Sendable () -> CodexUsageWording
    private var retryNoEarlierThan: Date?

    /// - Parameters:
    ///   - sourceName: where the sign-in lives, as the account row shows it.
    ///   - archive: keeps the time before which the source is not asked again.
    ///   - showsExtras: whether the Spark and code review windows are listed.
    public init(id: String, displayName: String, glyphName: String, signInRoute: UsageSignInRoute,
                authURL: URL, sourceName: String, manageURL: URL?,
                archive: UsageArchive, showsExtras: @escaping @Sendable () -> Bool,
                wording: @escaping @Sendable () -> CodexUsageWording) {
        self.id = id
        self.displayName = displayName
        self.glyphName = glyphName
        self.signInRoute = signInRoute
        self.authURL = authURL
        self.sourceName = sourceName
        self.manageURL = manageURL
        self.archive = archive
        self.showsExtras = showsExtras
        self.wording = wording
        self.retryNoEarlierThan = archive.loadBackoffUntil(providerID: id)
    }

    public nonisolated func account() -> UsageAccount? {
        guard let identity = CodexAuthFile.identity(from: authURL) else { return nil }
        return UsageAccount(label: identity.email, plan: identity.plan, source: sourceName, manageURL: manageURL)
    }

    public func fetchSnapshot() async throws -> UsageSnapshot {
        let now = Date()
        if let retryNoEarlierThan, retryNoEarlierThan > now {
            throw UsageSourceError.rateLimited(retryAfter: retryNoEarlierThan.timeIntervalSince(now))
        }

        let credential = try Self.credential(from: authURL)
        let request = Self.request("usage", credential: credential)
        let (data, response) = try await session.data(for: request)
        let http = response as? HTTPURLResponse
        let status = http?.statusCode ?? 0
        if status == 401 || status == 403 { throw UsageSourceError.needsAuth }
        if status == 429 {
            let receivedAt = Date()
            let delay = RightKitRetryAfter.backoff(
                attempt: 0,
                retryAfter: RightKitRetryAfter.seconds(http?.value(forHTTPHeaderField: "Retry-After"), now: receivedAt))
            retryNoEarlierThan = receivedAt.addingTimeInterval(delay)
            archive.saveBackoffUntil(retryNoEarlierThan, providerID: id)
            throw UsageSourceError.rateLimited(retryAfter: delay)
        }
        guard (200..<300).contains(status) else {
            throw UsageSourceError.badResponse(status: status)
        }

        async let resetCredits = Self.fetchResetCredits(session: session, credential: credential)

        let words = wording()
        var windows = try Self.windows(from: data, includeExtras: showsExtras(), wording: words)

        var extra: [UsageLimitWindow] = []
        if let credits = CodexUsagePayload.creditBalance(from: data).flatMap(words.balance) {
            extra.append(UsageLimitWindow(id: "credit-balance", label: words.availableCredits, detail: credits))
        }
        if let end = CodexAuthFile.subscriptionEnd(from: authURL) {
            extra.append(UsageLimitWindow(id: "plan-renewal", label: words.planActiveUntil,
                                          detail: words.date(end)))
        }
        windows.insert(contentsOf: extra,
                       at: windows.firstIndex { $0.group != nil } ?? windows.count)
        retryNoEarlierThan = nil
        archive.saveBackoffUntil(nil, providerID: id)
        return UsageSnapshot(
            id: id, displayName: displayName, glyphName: glyphName,
            fidelity: .official, status: .ok, windows: windows,
            headlineID: "primary",
            weeklyID: "secondary",
            plan: CodexUsagePayload.planType(from: data)?.nonEmptyPlan ?? account()?.plan?.nonEmptyPlan,
            resetCredits: await resetCredits
        )
    }

    private static func credential(from url: URL) throws -> CodexAuthFile.Credential {
        do {
            return try CodexAuthFile.load(from: url)
        } catch CodexAuthFile.Failure.expired {
            throw UsageSourceError.credentialExpired
        } catch {
            throw UsageSourceError.needsAuth
        }
    }

    private static func request(_ path: String, credential: CodexAuthFile.Credential) -> URLRequest {
        var request = URLRequest(
            url: URL(string: "https://chatgpt.com/backend-api/wham/\(path)")!,
            cachePolicy: .reloadIgnoringLocalCacheData,
            timeoutInterval: 15
        )
        request.httpMethod = "GET"
        request.setValue("Bearer \(credential.accessToken)", forHTTPHeaderField: "Authorization")
        request.setValue(credential.accountID, forHTTPHeaderField: "ChatGPT-Account-Id")
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        request.setValue("no-cache, no-store", forHTTPHeaderField: "Cache-Control")
        return request
    }

    private static func fetchResetCredits(
        session: URLSession,
        credential: CodexAuthFile.Credential
    ) async -> UsageResetCredits? {
        var request = Self.request("rate-limit-reset-credits", credential: credential)
        request.setValue("codex-1", forHTTPHeaderField: "OpenAI-Beta")

        do {
            let (data, response) = try await session.data(for: request)
            let status = (response as? HTTPURLResponse)?.statusCode ?? 0
            guard (200..<300).contains(status) else { return nil }
            return try CodexUsagePayload.resetCredits(from: data)
        } catch {
            return nil
        }
    }

    static func windows(from data: Data, now: Date = Date(), includeExtras: Bool,
                        wording: CodexUsageWording) throws -> [UsageLimitWindow] {
        let reading: CodexUsagePayload.Reading
        do {
            reading = try CodexUsagePayload.reading(from: data, now: now, includeExtras: includeExtras)
        } catch {
            throw UsageSourceError.badResponse(status: 0)
        }

        var windows = reading.windows.map { window in
            UsageLimitWindow(
                id: window.id,
                group: window.group.map(wording.group),
                label: wording.row(window.length),
                usedFraction: window.usedFraction,
                resetsAt: window.resetsAt,
                duration: window.duration)
        }
        if let credit = reading.creditLimit {
            windows.append(UsageLimitWindow(id: "credits", label: wording.credits,
                                            usedFraction: credit.usedFraction,
                                            remaining: credit.remaining,
                                            used: credit.used,
                                            resetsAt: credit.resetsAt))
        }
        guard !windows.isEmpty else {
            throw UsageSourceError.nothingMetered(wording.nothingMetered)
        }
        return windows
    }
}
#endif
