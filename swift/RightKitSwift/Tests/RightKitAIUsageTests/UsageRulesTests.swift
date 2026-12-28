#if os(macOS)
import Combine
import RightKitSystem
import XCTest
@testable import RightKitAIUsage

@MainActor
final class UsageRulesTests: XCTestCase {
    private let now = Date(timeIntervalSince1970: 1_800_000_000)
    private let day: TimeInterval = 86_400

    private func snapshot(_ windows: [UsageLimitWindow], headline: String? = nil, weekly: String? = nil,
                          status: UsageStatus = .ok) -> UsageSnapshot {
        UsageSnapshot(id: "a", displayName: "A", glyphName: "a", fidelity: .official, status: status,
                      windows: windows, headlineID: headline, weeklyID: weekly)
    }

    private func session(_ used: Double, resetsIn: TimeInterval, at time: Date) -> UsageSnapshot {
        snapshot([UsageLimitWindow(id: "session", label: "Session", usedFraction: used,
                                   resetsAt: time.addingTimeInterval(resetsIn))])
    }

    func testPercentKeepsTenthsAtBothEnds() {
        XCTAssertEqual(UsagePercent.text(for: 0.005), "0.5")
        XCTAssertEqual(UsagePercent.text(for: 0.0001), "<0.1")
        XCTAssertEqual(UsagePercent.halves(for: 0.995).left, "0.5")
        XCTAssertEqual(UsagePercent.halves(for: 0.425).used, "43")
        XCTAssertEqual(UsagePercent.rounded(1.4), 100)
    }

    func testOnlyAnUnblockedReadingWithoutItsOwnBandRamps() {
        func tone(blocked: Bool = false, override: UsageBand? = nil, ramps: Bool = true) -> UsageTone {
            UsageBand.tone(for: 0.25, isBlocked: blocked, override: override, ramps: ramps,
                           watchLimit: 0.5, criticalLimit: 0.8)
        }
        XCTAssertEqual(tone(), .ramp(.beforeWatch(0.5)))
        XCTAssertEqual(tone(ramps: false), .band(.ample))
        XCTAssertEqual(tone(blocked: true), .band(.exhausted))
        XCTAssertEqual(tone(override: .critical), .band(.critical))
    }

    func testAResetAlreadyPastSaysNothing() {
        XCTAssertEqual(UsageBlock(reason: "r", resetsAt: now.addingTimeInterval(1)).upcomingReset(at: now),
                       now.addingTimeInterval(1))
        XCTAssertNil(UsageBlock(reason: "r", resetsAt: now).upcomingReset(at: now))
        XCTAssertNil(UsageBlock(reason: "r", resetsAt: nil).upcomingReset(at: now))
    }

    func testABlockComesBeforeTheOverrideAndTheLimits() {
        func band(_ used: Double?, blocked: Bool = false, override: UsageBand? = nil) -> UsageBand {
            .band(for: used, isBlocked: blocked, override: override, watchLimit: 0.7, criticalLimit: 0.9)
        }
        XCTAssertEqual([band(nil), band(0.7), band(0.9), band(1)], [.ample, .watch, .critical, .exhausted])
        XCTAssertEqual(band(0.1, override: .critical), .critical)
        XCTAssertEqual(band(0.1, blocked: true, override: .ample), .exhausted)
        XCTAssertEqual(UsageRampPosition(usedFraction: 0.25, watchLimit: 0.5), .beforeWatch(0.5))
        XCTAssertEqual(UsageRampPosition(usedFraction: 0.75, watchLimit: 0.5), .afterWatch(0.5))
        XCTAssertEqual(UsageRampPosition(usedFraction: 1, watchLimit: 1), .flat(full: true))
    }

    func testReadingTextPairsTwoSharesOnly() {
        let windows = [UsageLimitWindow(id: "s", label: "", usedFraction: 0.25),
                       UsageLimitWindow(id: "w", label: "", usedFraction: 0.5)]
        let reading = snapshot(windows, headline: "s", weekly: "w")
        XCTAssertEqual(reading.readingText(withWeekly: true, empty: "-"), "25%/50%")
        XCTAssertEqual(reading.readingText(withWeekly: false, empty: "-"), "25%")
        XCTAssertEqual(snapshot([]).readingText(withWeekly: true, empty: "-"), "-")
        XCTAssertEqual(snapshot([UsageLimitWindow(id: "s", label: "", remaining: 12_345)])
            .readingText(withWeekly: true, empty: "-"), "12k")
    }

    func testPaceComparesUseWithTheTimeGone() {
        let window = UsageLimitWindow(id: "w", label: "", usedFraction: 0.6, resetsAt: now.addingTimeInterval(500),
                                      duration: 1000)
        XCTAssertEqual(window.usagePace(now: now)?.figure, "10")
        XCTAssertEqual(window.usagePace(now: now)?.isDeficit, true)
        XCTAssertNil(window.usagePace(now: now.addingTimeInterval(500)))
    }

    func testDailyPaceLeadsWithTodaysShare() throws {
        let weekly = UsageLimitWindow(id: "weekly_all", label: "", usedFraction: 1.0 / 7,
                                      resetsAt: now.addingTimeInterval(5.5 * day))
        let paced = UsageDailyPace.apply(to: snapshot([weekly]), label: "Today", now: now)
        let first = try XCTUnwrap(paced.windows.first)
        XCTAssertEqual(paced.headlineID, UsageDailyPace.windowID)
        XCTAssertEqual(try XCTUnwrap(first.usedFraction), 0.5, accuracy: 0.0001)
        XCTAssertEqual(first.resetsAt, now.addingTimeInterval(0.5 * day))
    }

    func testTheWeekLeadsOnlyWhenItIsTheLongerWindow() {
        let windows = [UsageLimitWindow(id: "s", label: "", usedFraction: 0.1, duration: 5 * 3600),
                       UsageLimitWindow(id: "w", label: "", usedFraction: 0.2, duration: 7 * day)]
        let led = UsageWeeklyHeadline.apply(to: snapshot(windows, headline: "s", weekly: "w"))
        XCTAssertEqual([led.headlineID, led.weeklyID], ["w", "s"])
        let month = [UsageLimitWindow(id: "s", label: "", usedFraction: 0.1, duration: 30 * day), windows[1]]
        XCTAssertEqual(UsageWeeklyHeadline.apply(to: snapshot(month, headline: "s", weekly: "w")).headlineID, "s")
    }

    func testAResetIsReportedOnceWhenTheDateRollsOver() {
        var time = now
        var reported: [UsageAlert] = []
        let watcher = UsageResetWatcher(report: { reported.append($0) }, now: { time })
        watcher.observe([session(0.8, resetsIn: 60, at: time)])
        time = now.addingTimeInterval(61)
        watcher.observe([session(0.1, resetsIn: 3600, at: time)])
        watcher.observe([session(0.1, resetsIn: 3600, at: time)])
        XCTAssertEqual(reported.map(\.kind), [.reset])
        XCTAssertEqual(reported.first?.previousFraction, 0.8)
    }

    func testAnArchivedEntryKeepsLiveCodexWindowsAndKnownMarks() throws {
        let suite = "usage-archive-tests-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let archive = UsageArchive(defaults: defaults, key: "k", backoffKey: "b", primaryID: "p",
                                   isKnownGlyph: { $0 == "a" }, isCodex: { $0 == "a" })
        let live = UsageLimitWindow(id: "primary", label: "", usedFraction: 0.5)
        let gone = UsageLimitWindow(id: "credits", label: "", usedFraction: 0.5)
        archive.save(["a": (snapshot([live, gone]), now)])
        XCTAssertEqual(archive.load()["a"]?.snapshot.windows.map(\.id), ["primary"])
        XCTAssertEqual(archive.load()["a"]?.snapshot.status, .stale(since: now))
        let strict = UsageArchive(defaults: defaults, key: "k", backoffKey: "b", primaryID: "p",
                                  isKnownGlyph: { _ in false }, isCodex: { _ in false })
        XCTAssertTrue(strict.load().isEmpty)
    }

    func testTheStoreKeepsTheLastReadingWhenAReadFails() async throws {
        let suite = "usage-store-tests-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let source = StubSource(id: "b")
        let first = StubSource(id: "first")
        let store = UsageStore(
            providers: [source, first],
            host: UsageStoreHost(
                claudeID: "claude", firstID: "first", livelySystemIDs: [],
                languageDidChange: Notification.Name("usage-store-tests"), failure: { "\($0)" }, liveAccountName: { $0 },
                isCommandInstalled: { _ in false }, runInTerminal: { _, _ in }, isDetailWanted: { false },
                setDetailWanted: { _, _ in }, onTick: { _ in }, log: UsageLog(write: { _, _ in }, record: { _, _ in })),
            archive: UsageArchive(defaults: defaults, key: "k", backoffKey: "b", primaryID: "p",
                                  isKnownGlyph: { _ in true }, isCodex: { _ in false }))
        XCTAssertEqual(store.notchSnapshots.map(\.id), ["first", "b"])
        await store.refresh(providerID: "b")?.value
        source.error = .timedOut
        await store.refresh(providerID: "b")?.value
        let kept = try XCTUnwrap(store.snapshots.first { $0.id == "b" })
        XCTAssertEqual(kept.usedFraction, 0.4)
        XCTAssertEqual(kept.lastError, "noResponse")
        source.error = .needsAuth
        await store.refresh(providerID: "b")?.value
        XCTAssertEqual(store.snapshots.first { $0.id == "b" }?.hasReading, false)
    }

    func testOnlyTheClaudeSourcesUseTheKeychain() throws {
        let suite = "usage-keychain-tests-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let store = UsageStore(
            providers: ["claude", "claude-work", "claudex", "codex"].map { StubSource(id: $0) },
            host: UsageStoreHost(
                claudeID: "claude", firstID: "claude", livelySystemIDs: [],
                languageDidChange: Notification.Name("usage-keychain-tests"), failure: { "\($0)" },
                liveAccountName: { $0 }, isCommandInstalled: { _ in false }, runInTerminal: { _, _ in },
                isDetailWanted: { false }, setDetailWanted: { _, _ in }, onTick: { _ in },
                log: UsageLog(write: { _, _ in }, record: { _, _ in })),
            archive: UsageArchive(defaults: defaults, key: "k", backoffKey: "b", primaryID: "p",
                                  isKnownGlyph: { _ in true }, isCodex: { _ in false }))
        let uses = Dictionary(uniqueKeysWithValues: store.providerSummaries.map { ($0.id, $0.usesKeychain) })
        XCTAssertEqual(uses, ["claude": true, "claude-work": true, "claudex": false, "codex": false])
    }

    func testWarningsSkipExcludedAndStaleReadingsAndAMissingShareWarnsNothing() {
        func reading(_ id: String, _ used: Double?, status: UsageStatus = .ok) -> UsageSnapshot {
            UsageSnapshot(id: id, displayName: id, glyphName: id, fidelity: .official, status: status,
                          windows: [UsageLimitWindow(id: "session", label: "", usedFraction: used)])
        }
        let warnings = RightKitUsageWarning.list(
            from: [reading("full", 0.97), reading("skipped", 0.99), reading("old", 0.99, status: .stale(since: now)),
                   reading("unshared", nil), reading("fine", 0.2)],
            excluding: { $0.id == "skipped" }, watchLimit: 0.75, criticalLimit: 0.9)
        XCTAssertEqual(warnings.map(\.name), ["full"])
        XCTAssertEqual(warnings.first?.percent, 97)
    }

    func testLookingAtTheDrivesDropsTheCachedCapacitiesThenReadsAgain() async throws {
        let suite = "usage-drives-tests-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let source = StubSource(id: "d")
        let store = UsageStore(
            providers: [source],
            host: UsageStoreHost(
                claudeID: "claude", firstID: "d", livelySystemIDs: [],
                languageDidChange: Notification.Name("usage-drives-tests"), failure: { "\($0)" },
                liveAccountName: { $0 }, isCommandInstalled: { _ in false }, runInTerminal: { _, _ in },
                isDetailWanted: { false }, setDetailWanted: { _, _ in }, onTick: { _ in },
                log: UsageLog(write: { _, _ in }, record: { _, _ in })),
            archive: UsageArchive(defaults: defaults, key: "k", backoffKey: "b", primaryID: "p",
                                  isKnownGlyph: { _ in true }, isCodex: { _ in false }))
        var forgotten = 0
        XCTAssertNil(store.lookAtDrives(false, gaugeID: "d") { forgotten += 1 })
        XCTAssertEqual(forgotten, 0)
        var readsWhenForgotten: Int?
        await store.lookAtDrives(true, gaugeID: "d") { readsWhenForgotten = source.reads }?.value
        XCTAssertEqual(readsWhenForgotten, 0)
        XCTAssertEqual(source.reads, 1)
    }

    func testAStaleOrMissingDriveReadingSaysNothing() {
        func reading(_ status: UsageStatus) -> UsageSnapshot {
            UsageSnapshot(id: "d", displayName: "d", glyphName: "d", fidelity: .official, status: status, windows: [])
        }
        XCTAssertNotNil(RightKitDiskGauge.current("d", in: [reading(.ok)]))
        XCTAssertNil(RightKitDiskGauge.current("d", in: [reading(.stale(since: Date()))]))
        XCTAssertNil(RightKitDiskGauge.current("other", in: [reading(.ok)]))
    }

    func testOnlyMeasuredDrivesThatAreNotImagesAreListed() {
        let windows = [
            UsageLimitWindow(id: RightKitDiskGauge.rowID(volume: "a"), label: "", usedFraction: 0.5),
            UsageLimitWindow(id: RightKitDiskGauge.rowID(volume: "unread"), label: ""),
            UsageLimitWindow(id: RightKitDiskGauge.rowID(volume: "image"), label: "", usedFraction: 0.5),
        ]
        let drives = RightKitDiskGauge.measuredDrives(in: windows) { $0.hasSuffix("image") }
        XCTAssertEqual(drives.map(\.id), [RightKitDiskGauge.rowID(volume: "a")])
    }

    func testTheWholeLimitIsTheLimitReached() {
        func alert(_ threshold: Int) -> UsageThresholdAlert {
            UsageThresholdAlert(threshold: threshold, providerID: "a", providerName: "a", windowLabel: "",
                                glyphName: "a", usedPercent: threshold, resetsAt: nil)
        }
        XCTAssertFalse(alert(99).isLimitReached)
        XCTAssertTrue(alert(100).isLimitReached)
        XCTAssertTrue(alert(120).isLimitReached)
    }

    func testPublishedChangesFireForAChangedFigureAndNotForTheSameReadingAgain() async throws {
        let suite = "usage-changes-tests-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let source = StubSource(id: "b")
        let store = UsageStore(
            providers: [source],
            host: UsageStoreHost(
                claudeID: "claude", firstID: "b", livelySystemIDs: [],
                languageDidChange: Notification.Name("usage-changes-tests"), failure: { "\($0)" },
                liveAccountName: { $0 }, isCommandInstalled: { _ in false }, runInTerminal: { _, _ in },
                isDetailWanted: { false }, setDetailWanted: { _, _ in }, onTick: { _ in },
                log: UsageLog(write: { _, _ in }, record: { _, _ in })),
            archive: UsageArchive(defaults: defaults, key: "k", backoffKey: "b", primaryID: "p",
                                  isKnownGlyph: { _ in true }, isCodex: { _ in false }))
        source.readAt = now
        source.used = 0.21
        var fired = 0
        let watch = store.publishedChanges.sink { fired += 1 }
        defer { watch.cancel() }
        XCTAssertEqual(fired, 1)
        await store.refresh(providerID: "b")?.value
        var read = fired
        await store.refresh(providerID: "b")?.value
        XCTAssertEqual(fired, read)
        source.used = 0.79
        await store.refresh(providerID: "b")?.value
        XCTAssertGreaterThan(fired, read)
        read = fired
        source.readAt = now.addingTimeInterval(30)
        await store.refresh(providerID: "b")?.value
        XCTAssertGreaterThan(fired, read)
        read = fired
        source.error = .needsAuth
        await store.refresh(providerID: "b")?.value
        XCTAssertGreaterThan(fired, read)
    }
}

final class UsageRememberedReadingTests: XCTestCase {
    func testRememberedReadingsAreStaleSortedAndLeaveOutTheDisconnected() {
        let read = Date(timeIntervalSince1970: 1_700_000_000)
        func item(_ id: String) -> (snapshot: UsageSnapshot, fetchedAt: Date) {
            (UsageSnapshot(id: id, displayName: id, glyphName: id, fidelity: .official, status: .ok, windows: []), read)
        }
        let shown = UsageArchive.readings(
            ["b": item("b"), "a": item("a"), "gone": item("gone")], without: ["gone"], nicknames: ["b": "Work"])
        XCTAssertEqual(shown.map(\.id), ["a", "b"])
        XCTAssertEqual(shown.map(\.displayName), ["a", "Work"])
        XCTAssertEqual(shown.map(\.status), [.stale(since: read), .stale(since: read)])
        XCTAssertEqual(shown.map(\.readAt), [read, read])
    }

    @MainActor
    func testLaunchReadingsFillInUnreadSourcesInTheSavedOrder() throws {
        let suite = "usage-launch-tests-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let archive = UsageArchive(defaults: defaults, key: "k", backoffKey: "b", primaryID: "p",
                                   isKnownGlyph: { _ in true }, isCodex: { _ in false })
        archive.save(["a": (UsageSnapshot(id: "a", displayName: "a", glyphName: "a", fidelity: .official,
                                          status: .ok, windows: []), Date())])
        var asked: [String] = []
        let shown = UsageStore.launchReadings(
            archive: archive, sources: [StubSource(id: "a"), StubSource(id: "b"), StubSource(id: "gone")],
            order: ["b"], nicknames: ["a": "Work"],
            disconnected: { asked = $0; return ["gone"] })
        XCTAssertEqual(asked, ["a", "b", "gone"])
        XCTAssertEqual(shown.map(\.id), ["b", "a"])
        XCTAssertEqual(shown.map(\.displayName), ["b", "Work"])
    }
}

private final class StubSource: UsageSource {
    let id: String
    var error: UsageSourceError?
    var reads = 0
    var used = 0.4
    var readAt: Date?
    var displayName: String { id }
    var glyphName: String { id }
    var signInRoute: UsageSignInRoute { .modal(name: "") }

    init(id: String) { self.id = id }

    func fetchSnapshot() async throws -> UsageSnapshot {
        reads += 1
        if let error { throw error }
        return UsageSnapshot(id: id, displayName: id, glyphName: id, fidelity: .official, status: .ok,
                             windows: [UsageLimitWindow(id: "w", label: "", usedFraction: used)], readAt: readAt)
    }
}
#endif
