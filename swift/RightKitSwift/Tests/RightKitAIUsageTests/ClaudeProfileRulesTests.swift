#if os(macOS)
import Foundation
import RightKitAgentSessions
import XCTest
@testable import RightKitAIUsage

/// The keychain is always the injected closure here; no test reaches the real one.
final class ClaudeProfileRulesTests: XCTestCase {
    private var home: URL!

    override func setUpWithError() throws {
        home = FileManager.default.temporaryDirectory.appendingPathComponent("claude-rules-\(UUID().uuidString)")
        for name in [".claude", ".claude-work", ".claude-bare", "managed/one"] {
            let projects = home.appendingPathComponent(name).appendingPathComponent("projects")
            try FileManager.default.createDirectory(at: projects, withIntermediateDirectories: true)
        }
    }

    override func tearDownWithError() throws {
        try FileManager.default.removeItem(at: home)
    }

    private var work: RightKitClaudeProfile {
        RightKitClaudeProfile(slug: "work", configDirectory: home.appendingPathComponent(".claude-work"))
    }

    func testAProfileHasACredentialWhenAnItemExistsUnderItsServices() {
        var asked: [[String]] = []
        XCTAssertTrue(work.hasKeychainCredential { asked.append($0); return true })
        XCTAssertFalse(work.hasKeychainCredential { _ in false })
        XCTAssertEqual(asked, [work.keychainServices])
    }

    func testDiscoveryLeavesOutAProfileWithoutAKeychainItem() {
        let held = work.keychainServices
        var ignored: [String?] = []
        let found = RightKitClaudeProfile.discover(
            home: home, withoutCredential: { ignored.append($0.slug) }, keychainItemExists: { $0 == held })
        XCTAssertEqual(found.map(\.slug), [nil, "work"])
        XCTAssertEqual(ignored, ["bare"])
    }

    func testManagedAccountsNeedAKeychainItemToo() {
        let managed = home.appendingPathComponent("managed")
        func slugs(_ exists: Bool) -> [String?] {
            RightKitClaudeProfile.all(home: home, managedAccounts: managed, withoutCredential: { _ in },
                                      keychainItemExists: { _ in exists }).map(\.slug)
        }
        XCTAssertEqual(slugs(false), [nil])
        XCTAssertEqual(slugs(true), [nil, "bare", "work", "cli-one"])
    }

    func testEveryProfileSignsInByItsOwnCommand() {
        for profile in [RightKitClaudeProfile.default(home: home), work] {
            XCTAssertEqual(profile.signInRoute(name: "n"), .command(
                "\(profile.signInCommand) auth login", name: "n",
                install: URL(string: "https://docs.claude.com/en/docs/claude-code/setup")))
        }
    }

    func testTheDesktopConfigAndTheSessionFoldersSitUnderTheHome() {
        XCTAssertEqual(RightKitClaudeAccountWatcher.defaultConfigURL(home: home).path,
                       home.path + "/Library/Application Support/Claude/config.json")
        XCTAssertEqual(RightKitClaudeProfile.default(home: home).sessionsDirectory.path,
                       home.path + "/.claude/sessions")
    }
}
#endif
