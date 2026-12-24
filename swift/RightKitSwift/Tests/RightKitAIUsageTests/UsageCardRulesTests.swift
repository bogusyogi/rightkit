import XCTest
@testable import RightKitAIUsage

final class UsageCardRulesTests: XCTestCase {
    private func snapshot(_ status: UsageStatus, windows: [UsageLimitWindow], accessory: String? = nil) -> UsageSnapshot {
        UsageSnapshot(id: "disks", displayName: "Disks", glyphName: "disk", fidelity: .official, status: status,
                      windows: windows, headerAccessory: accessory)
    }

    func testAStaleReadingHasAnAgeOnlyWhileThereIsSomethingToShow() {
        let since = Date(timeIntervalSince1970: 100)
        let window = UsageLimitWindow(id: "a", label: "A")
        XCTAssertEqual(snapshot(.stale(since: since), windows: [window]).staleReadingSince, since)
        XCTAssertNil(snapshot(.stale(since: since), windows: []).staleReadingSince)
        XCTAssertNil(snapshot(.stale(since: .distantPast), windows: [window]).staleReadingSince)
        XCTAssertNil(snapshot(.ok, windows: [window]).staleReadingSince)
    }

    func testTheHeaderNoteOrder() {
        let own = snapshot(.ok, windows: [], accessory: "own")
        let plain = snapshot(.ok, windows: [])
        XCTAssertEqual(own.headerNote(activity: "busy", freshness: nil, staleAge: "old"), "own")
        XCTAssertEqual(plain.headerNote(activity: "busy", freshness: nil, staleAge: "old"), "busy")
        XCTAssertEqual(plain.headerNote(activity: nil, freshness: nil, staleAge: "old"), "old")
        XCTAssertNil(plain.headerNote(activity: nil, freshness: "read now", staleAge: "old"))
    }

#if os(macOS)
    func testLimitNames() {
        func name(_ kind: UsageAlertKind, id: String, duration: TimeInterval? = nil) -> UsageAlert.LimitName {
            let window = UsageLimitWindow(id: id, label: "Opus", duration: duration)
            return UsageAlert(kind: kind, snapshot: snapshot(.ok, windows: [window]), window: window,
                              previousFraction: 0.5, currentFraction: 1).limitName
        }
        XCTAssertEqual(name(.sessionLimitReached, id: "session", duration: 5 * 3600), .fiveHour)
        XCTAssertEqual(name(.sessionLimitReached, id: "session"), .session)
        XCTAssertEqual(name(.weeklyLimitReached, id: "weekly_all"), .weekly)
        XCTAssertEqual(name(.weeklyLimitReached, id: "secondary"), .weekly)
        XCTAssertEqual(name(.weeklyLimitReached, id: "weekly_opus"), .labelled("Opus"))
    }

    @MainActor
    func testADriveAlertNamesTheDriveAndWhatCouldBeFreed() {
        var alerts: [RightKitDiskGaugeWatcher.Alert] = []
        let watcher = RightKitDiskGaugeWatcher(
            gaugeID: "disks", isImage: { $0 == "disk:image" },
            detail: { free, reclaimable in free + "|" + (reclaimable ?? "-") },
            deliver: { alerts.append($0) })
        let drive = RightKitDiskGauge.rowID(volume: "one")
        watcher.observe([snapshot(.ok, windows: [
            UsageLimitWindow(id: drive, label: "One", usedFraction: 0.99, detail: "free"),
            UsageLimitWindow(id: RightKitDiskGauge.reclaimRowID(for: drive), label: "", detail: "more"),
            UsageLimitWindow(id: "disk:image", label: "Image", usedFraction: 1),
        ])])
        XCTAssertEqual(alerts.map(\.name), ["One"])
        XCTAssertEqual(alerts.first?.detail, "free|more")
        XCTAssertEqual(alerts.first?.critical, true)
    }
#endif
}
