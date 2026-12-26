#if os(macOS)
import Foundation
import RightKitAgentSessions
import RightKitApprovals
import XCTest

@testable import RightKitAIUsage

@MainActor
final class HostNotchAccountsTests: XCTestCase {
    private func row(
        account: UsageAccount? = nil, signInFailed: Bool = false, usesKeychain: Bool, claudeID: String
    ) -> HostNotchState.Account {
        let claude = HostClaudeLogin(
            id: claudeID, book: nil, profile: .default(home: URL(fileURLWithPath: "/nowhere")),
            trackedAccountID: { nil }, cliAccounts: { ["count": 1] })
        return HostNotchState.Account(
            source: UsageSourceSummary(
                id: "one", name: "One", glyphName: "g", account: account, signIn: .guidance("how"),
                signInFailed: signInFailed),
            snapshot: nil, isConnected: true, usesKeychain: usesKeychain, keychainRescueAgreed: true,
            signInExplanation: "how", signInTitle: nil, signInFailedText: "failed",
            profileSummary: { $0.source }, claude: claude)
    }

    func testKeychainAgreementAndSignInFailure() {
        XCTAssertFalse(row(usesKeychain: false, claudeID: "other").keychainFallbackAgreed)
        XCTAssertTrue(row(usesKeychain: true, claudeID: "other").keychainFallbackAgreed)
        XCTAssertEqual(row(signInFailed: true, usesKeychain: false, claudeID: "other").signInError, "failed")
        let known = UsageAccount(label: "a", plan: nil, source: "s", manageURL: nil)
        let signedIn = row(account: known, signInFailed: true, usesKeychain: false, claudeID: "other")
        XCTAssertNil(signedIn.signInError)
        XCTAssertEqual(signedIn.profile?.summary, "s")
    }

    func testOnlyTheClaudeRowCarriesTheClaudeLogin() {
        XCTAssertNil(row(usesKeychain: false, claudeID: "other").claudeCliAccount)
        XCTAssertNotNil(row(usesKeychain: false, claudeID: "one").claudeCliAccount)
        XCTAssertNil(row(usesKeychain: false, claudeID: "one").claudeAccounts)
    }
}
#endif
