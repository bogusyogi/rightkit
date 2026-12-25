#if os(macOS)
import Foundation
import RightKitAgentSessions
import XCTest
@testable import RightKitAIUsage

/// The rules a reading passes through before it is shown: which rows it has, whether two sign-ins are the same
/// account, when a source counts as stopped, and the names in the account book.
final class UsageReaderRulesTests: XCTestCase {
    private let now = Date(timeIntervalSince1970: 1_800_000_000)
    private let wording = ClaudeUsageWording(
        row: { "row \($0)" }, weeklyModel: { "\($0) weekly" }, spendLimit: "spend", planRenewal: "renewal",
        planRenewalDetail: "unknown", noReading: "none", resetSinceRead: "reset", neverRead: " never",
        nothingMetered: "nothing", noDesktopFigures: "no figures", otherLogin: { _, _ in "other" })
    private let log = UsageLog(write: { _, _ in }, record: { _, _ in })

    private func window(_ id: String, resetsIn seconds: TimeInterval?) -> UsageLimitWindow {
        UsageLimitWindow(id: id, label: id, usedFraction: 0.5, resetsAt: seconds.map { now.addingTimeInterval($0) })
    }

    func testClaudeRowsMergeTheOldWindowsAndEndWithTheSpendLimit() throws {
        let response = try ClaudeUsageResponse.decoder.decode(ClaudeUsageResponse.self, from: Data("""
        {"limits": [{"kind": "weekly_scoped", "percent": 10, "resets_at": "2027-01-20T00:00:00Z",
                     "scope": {"model": {"display_name": "Opus"}}},
                    {"kind": "session", "percent": 25, "resets_at": "2027-01-16T00:00:00Z"}],
         "five_hour": {"utilization": 99, "resets_at": "2027-01-16T00:00:00Z"},
         "seven_day": {"utilization": 40, "resets_at": "2027-01-20T00:00:00Z"},
         "spend": {"used": {"amount_minor": 500, "currency": "EUR"}, "limit": {"amount_minor": 1000}}}
        """.utf8))
        let rows = response.limitWindows(wording)
        XCTAssertEqual(rows.map(\.id), ["session", "weekly_all", "weekly_scoped", "spend"])
        XCTAssertEqual(rows.map(\.label), ["row session", "row weekly_all", "Opus weekly", "spend"])
        XCTAssertEqual(rows[0].usedFraction, 0.25)
        XCTAssertEqual(rows[3].money, UsageMoneyBreakdown(currency: "EUR", spent: 5, remaining: 5))
        XCTAssertTrue(response.hasLimitWindows)
    }

    func testTwoSignInsMatchByTheirWeeklyReset() {
        let desktop = [window("weekly_all", resetsIn: 86_400)]
        XCTAssertEqual(ClaudeUsageReader.weeklyVerdict([window("weekly_all", resetsIn: 86_700)], desktop: desktop, now: now), .same)
        XCTAssertEqual(ClaudeUsageReader.weeklyVerdict([window("weekly_all", resetsIn: 90_000)], desktop: desktop, now: now), .different)
        XCTAssertEqual(ClaudeUsageReader.weeklyVerdict([window("session", resetsIn: 60)], desktop: desktop, now: now), .unknown)
        XCTAssertEqual(ClaudeUsageReader.planVerdict(config: "claude_max", login: "Max 20x"), .same)
        XCTAssertEqual(ClaudeUsageReader.planVerdict(config: "pro", login: "max"), .different)
        XCTAssertEqual(ClaudeUsageReader.planVerdict(config: nil, login: "max"), .unknown)
    }

    func testCodexWindowLengths() throws {
        func length(_ seconds: Int) throws -> CodexUsagePayload.Length? {
            try CodexUsagePayload.reading(from: Data("""
            {"rate_limit": {"primary_window": {"used_percent": 1, "limit_window_seconds": \(seconds)}}}
            """.utf8)).windows.first?.length
        }
        XCTAssertEqual(try length(1800), .minutes(30))
        XCTAssertEqual(try length(18_000), .hours(5))
        XCTAssertEqual(try length(604_800), .week)
        XCTAssertEqual(try length(2_592_000), .month)
        XCTAssertEqual(try length(172_800), .days(2))
        XCTAssertEqual(try length(0), .unstatedPrimary)
    }

    func testASourceCountsAsStoppedAfterADayAndNotAfterASuccess() throws {
        let name = "usage-health-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        let health = UsageSourceHealth(defaults: defaults, key: "failures", log: log)
        health.noteFailure(.oauth, now: now)
        health.noteFailure(.oauth, now: now.addingTimeInterval(3600))
        XCTAssertNil(health.stopped(now: now.addingTimeInterval(86_399)))
        let stopped = try XCTUnwrap(health.stopped(now: now.addingTimeInterval(86_400)))
        XCTAssertEqual(stopped.sources, [.oauth])
        XCTAssertEqual(stopped.since, now)
        health.noteSuccess(.oauth)
        XCTAssertNil(health.stopped(now: now.addingTimeInterval(90_000)))
    }

    @MainActor
    func testAClaudeAccountSwitchDropsTheOldReadingAndAsksAgain() async throws {
        let suite = "usage-switch-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(suite)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer {
            defaults.removePersistentDomain(forName: suite)
            try? FileManager.default.removeItem(at: folder)
        }
        let wording = self.wording
        let log = self.log
        let archive = UsageArchive(defaults: defaults, key: "k", backoffKey: "b", primaryID: "claude",
                                   isKnownGlyph: { _ in true }, isCodex: { _ in false })
        archive.save(["claude": (UsageSnapshot(id: "claude", displayName: "claude", glyphName: "claude",
                                               fidelity: .official, status: .ok,
                                               windows: [window("session", resetsIn: nil)]), Date())])
        // Holds the reader off the keychain and the network.
        archive.saveBackoffUntil(Date().addingTimeInterval(3600), providerID: "claude")
        let reader = ClaudeUsageReader(
            profile: RightKitClaudeProfile(slug: "switch", configDirectory: folder),
            host: ClaudeUsageHost(
                id: "claude", displayName: "claude", glyphName: "claude", signInRoute: .modal(name: ""),
                sourceName: "", manageURL: nil, desktopFolder: folder, keychainQueueLabel: suite,
                rescueAgreed: { false }, loginCount: { 1 }, archive: archive,
                health: UsageSourceHealth(defaults: defaults, key: "failures", log: log),
                stoppedNotice: { nil }, wording: { wording }, log: log),
            cli: nil)
        let store = UsageStore(
            providers: [reader],
            host: UsageStoreHost(
                claudeID: "claude", firstID: "claude", livelySystemIDs: [],
                languageDidChange: Notification.Name(suite), failure: { "\($0)" }, liveAccountName: { $0 },
                isCommandInstalled: { _ in false }, runInTerminal: { _, _ in }, isDetailWanted: { false },
                setDetailWanted: { _, _ in }, onTick: { _ in }, log: log),
            archive: archive)
        XCTAssertEqual(store.snapshots.map(\.hasReading), [true])

        await store.claudeAccountSwitched(reader)
        XCTAssertTrue(store.snapshots.isEmpty)
        XCTAssertNil(archive.load()["claude"])
        XCTAssertTrue(store.refreshing.contains("claude"), "asked again")

        await store.refresh(providerID: "claude")?.value
        XCTAssertEqual(store.snapshots.map(\.hasReading), [false])
    }

    @MainActor
    func testABadRowKeepsTheOtherAccountsAndTheFile() throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let url = folder.appendingPathComponent("claude-account-usage.json")
        let stored = #"{"schema":1,"accounts":[{"id":"a","ordinal":1,"customName":"Work","windows":[],"capturedAt":0},{"id":2}]}"#
        try Data(stored.utf8).write(to: url)
        let wording = self.wording
        let book = ClaudeAccountBook(
            stateFolder: folder, desktopFolder: folder, profilesFolder: "Profiles", wording: { wording })
        XCTAssertEqual(book.activeName(id: "a", email: nil), "Work")
        XCTAssertEqual(try Data(contentsOf: url.appendingPathExtension("bad")), Data(stored.utf8))
    }

    @MainActor
    func testTheBookNamesAccountsAndKeepsARename() throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: folder) }
        let id = "11111111-2222-3333-4444-555555555555"
        let desktop = folder.appendingPathComponent("desktop")
        try FileManager.default.createDirectory(
            at: desktop.appendingPathComponent("claude-code-sessions/\(id)"), withIntermediateDirectories: true)
        let wording = self.wording
        func open() -> ClaudeAccountBook {
            ClaudeAccountBook(stateFolder: folder, desktopFolder: desktop, profilesFolder: "Profiles", wording: { wording })
        }
        let book = open()
        XCTAssertEqual(book.published(activeID: id, codeID: nil, codeEmail: nil).first?["name"] as? String, "Claude A")
        book.rename(id: id, to: "Work")
        XCTAssertEqual(open().activeName(id: id, email: nil), "Work")
        book.forget(id: id, keepingActive: nil)
        XCTAssertNotNil(book.activeName(id: id, email: nil), "an account with a folder stays")
    }
}
#endif
