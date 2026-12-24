import Foundation
import XCTest
@testable import RightKitDiagnostics

private final class Records: @unchecked Sendable {
    var events: [(String, [String: Any])] = []
    var time: TimeInterval = 100
}

final class SupportReportAndTraceTests: XCTestCase {
    func testReportRedactsAndClampsAndOmitsPrivateContent() {
        let report = SupportDiagnosticsReport.make(
            appVersion: "1.0", build: "2", bundleIdentifier: "com.example.app", appGroup: "group.example",
            model: .init(identifier: "https://example.com/m?token=abc", phase: "ready", progressPercent: 140),
            recording: .init(
                state: "idle", hasCapturedAudio: true,
                latestTranscriptCharacterCount: -1, recentTranscriptCount: 3),
            textRules: .init(vocabularyCount: -5, snippetCount: 2),
            selectedPolishMode: "off", clipboardLocalOnlyExpirySeconds: 60, appShortcuts: ["toggle"],
            backTapViaShortcuts: true, actionButtonViaShortcuts: true, liveActivitiesConfigured: false)

        XCTAssertEqual(report.model.identifier, PrivacyRedactor.redacted)
        XCTAssertEqual(report.model.progressPercent, 100)
        XCTAssertEqual(report.recording.latestTranscriptCharacterCount, 0)
        XCTAssertEqual(report.textRules.vocabularyCount, 0)
        XCTAssertFalse(report.privacy.transcriptTextIncluded)
        XCTAssertFalse(report.jsonString().contains("token=abc"))
    }

    func testTimelineEmitsOneRecordThenLateMarks() {
        let records = Records()
        let timeline = StageTimeline(uptime: { records.time }, record: { records.events.append(($0, $1)) })
        timeline.begin(sessionID: "s", stage: "stop")
        records.time = 100.25
        timeline.mark("saved", sessionID: "s")
        timeline.finish(sessionID: "s", outcome: "done")
        records.time = 101
        timeline.mark("alert", sessionID: "s")

        XCTAssertEqual(records.events.map(\.0), ["utterance_timeline", "utterance_timeline_late"])
        XCTAssertEqual(records.events[0].1["stages"] as? String, "stop=0,saved=250")
        XCTAssertEqual(records.events[0].1["saved_ms"] as? Int, 250)
        XCTAssertEqual(records.events[1].1["ms"] as? Int, 1_000)
    }

    func testTraceKeepsJSONTypesAndCanTrimMidRecord() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let file = directory.appendingPathComponent("trace.jsonl")
        let trace = TraceRecorder(queueLabel: "test.trace", maxBytes: 128, trimsOnLineBoundary: false,
                                  fileURL: { file })
        trace.record("first", fields: ["count": 7])
        trace.flush()
        XCTAssertTrue(try String(contentsOf: file, encoding: .utf8).contains("\"count\":7"))

        try Data(repeating: 0x61, count: 200).write(to: file)
        trace.record("second")
        trace.flush()
        XCTAssertEqual(try Data(contentsOf: file).prefix(64), Data(repeating: 0x61, count: 64))
    }

    func testAppVersionLineFallsBackToTheNamedBuildElseTheVersion() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let bare = try XCTUnwrap(Bundle(url: directory))

        XCTAssertEqual(SupportDiagnosticsReport.appVersionLine(from: bare, fallbackVersion: "1").build, "1")
        XCTAssertEqual(SupportDiagnosticsReport.appVersionLine(from: bare, fallbackVersion: "?", fallbackBuild: "0").build, "0")
    }
}
