#if os(macOS)
import Foundation
import RightKitAgentSessions
import RightKitApprovals

/// The Claude login a host's notch state carries on one source's row.
@MainActor
public struct HostClaudeLogin {
    /// The id of the source whose row carries it.
    public let id: String
    public let book: ClaudeAccountBook?
    public let profile: RightKitClaudeProfile
    public let trackedAccountID: () -> String?
    /// The command-line accounts, as their owner publishes them.
    public let cliAccounts: () -> Any?

    public init(
        id: String, book: ClaudeAccountBook?, profile: RightKitClaudeProfile,
        trackedAccountID: @escaping () -> String?, cliAccounts: @escaping () -> Any?
    ) {
        self.id = id
        self.book = book
        self.profile = profile
        self.trackedAccountID = trackedAccountID
        self.cliAccounts = cliAccounts
    }
}

extension HostNotchState.Account {
    /// The row of a usage source. `keychainRescueAgreed` counts only for a source that uses the keychain,
    /// and `signInFailedText` shows only while a failed sign-in left no account.
    @MainActor
    public init(
        source: UsageSourceSummary, snapshot: UsageSnapshot?, isConnected: Bool, usesKeychain: Bool,
        keychainRescueAgreed: Bool, signInExplanation: String, signInTitle: String?, signInFailedText: String,
        profileSummary: (UsageAccount) -> String, claude: HostClaudeLogin?
    ) {
        self.init(
            id: source.id, name: source.name, isConnected: isConnected, usesKeychain: usesKeychain,
            refusedAccess: source.wasRefusedAccess, keychainFallbackAgreed: usesKeychain && keychainRescueAgreed,
            needsRenewal: source.needsSignInRenewal, signInExplanation: signInExplanation)
        profile = source.account.map { Profile(summary: profileSummary($0), label: $0.label, plan: $0.plan) }
        reading = snapshot.map { snapshot in
            Reading(
                limits: snapshot.windows.map {
                    Limit(label: $0.label, usedFraction: $0.usedFraction, seconds: $0.duration)
                },
                readAt: snapshot.readAt, lastError: snapshot.lastError, notice: snapshot.notice)
        }
        if let claude, claude.id == source.id {
            if let book = claude.book {
                let code = claude.profile.accountID()
                claudeAccounts = book.published(
                    activeID: claude.trackedAccountID(), codeID: code,
                    codeEmail: claude.profile.signedInAddress())
            }
            claudeCliAccount = claude.cliAccounts()
        }
        self.signInTitle = signInTitle
        if source.signInFailed, source.account == nil { signInError = signInFailedText }
    }
}
#endif
