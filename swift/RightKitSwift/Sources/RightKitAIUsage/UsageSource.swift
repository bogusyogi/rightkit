import Foundation
import os

/// A place that reports usage of one subscription, or of the machine itself.
public protocol UsageSource {
    var kind: UsageSourceKind { get }
    var id: String { get }
    var displayName: String { get }
    /// The host's name for the source's mark.
    var glyphName: String { get }
    func fetchSnapshot() async throws -> UsageSnapshot
    func fetchSnapshot(freshness: UsageFreshness) async throws -> UsageSnapshot
    func account() -> UsageAccount?
    var signInRoute: UsageSignInRoute { get }
    func signOut() async
    func presentSignIn()
    func forgetCachedCredential()
    var isVisibleWhenAbsent: Bool { get }
    var isWaitingForKeychainPrompt: Bool { get }
}

extension UsageSource {
    public var kind: UsageSourceKind { .usage }

    public func fetchSnapshot(freshness: UsageFreshness) async throws -> UsageSnapshot {
        try await fetchSnapshot()
    }

    public func account() -> UsageAccount? { nil }

    public func signOut() async {}

    public func presentSignIn() {}

    public func forgetCachedCredential() {}

    public var isVisibleWhenAbsent: Bool { true }

    public var isWaitingForKeychainPrompt: Bool { false }
}

public enum UsageSourceError: Error {
    case needsAuth
    case accessDenied
    case credentialExpired
    case signedOutByOwner
    case timedOut
    case waitingForPrompt
    case badResponse(status: Int)
    case apiError(String)
    case rateLimited(retryAfter: TimeInterval)
    case nothingMetered(String)
}

public struct UsageAccount: Equatable, Sendable {
    public let label: String?
    public let plan: String?
    public let source: String
    public let manageURL: URL?

    public init(label: String?, plan: String?, source: String, manageURL: URL?) {
        self.label = label
        self.plan = plan
        self.source = source
        self.manageURL = manageURL
    }
}

public enum UsageSignInRoute: Equatable, Sendable {
    case modal(name: String)
    case openApp(bundleID: String, name: String)
    case guidance(String)
    case command(String, name: String, install: URL? = nil)
}

public struct UsageSourceSummary: Identifiable, Equatable, Sendable {
    public var kind: UsageSourceKind
    public let id: String
    public let name: String
    /// The host's name for the source's mark.
    public let glyphName: String
    public let account: UsageAccount?
    public let signIn: UsageSignInRoute
    public var wasRefusedAccess: Bool
    public var needsSignInRenewal: Bool
    public var signInFailed: Bool
    /// The source reads its sign-in from the keychain.
    public var usesKeychain: Bool

    public init(
        kind: UsageSourceKind = .usage, id: String, name: String, glyphName: String, account: UsageAccount?,
        signIn: UsageSignInRoute, wasRefusedAccess: Bool = false, needsSignInRenewal: Bool = false,
        signInFailed: Bool = false, usesKeychain: Bool = false
    ) {
        self.kind = kind
        self.id = id
        self.name = name
        self.glyphName = glyphName
        self.account = account
        self.signIn = signIn
        self.wasRefusedAccess = wasRefusedAccess
        self.needsSignInRenewal = needsSignInRenewal
        self.signInFailed = signInFailed
        self.usesKeychain = usesKeychain
    }
}

/// Where the readers write: a line for the system log, or an event with counts for the diagnostics file.
public struct UsageLog: Sendable {
    public let write: @Sendable (OSLogType, String) -> Void
    public let record: @Sendable (_ event: String, _ counts: [String: Int]) -> Void

    public init(write: @escaping @Sendable (OSLogType, String) -> Void,
                record: @escaping @Sendable (_ event: String, _ counts: [String: Int]) -> Void) {
        self.write = write
        self.record = record
    }
}
