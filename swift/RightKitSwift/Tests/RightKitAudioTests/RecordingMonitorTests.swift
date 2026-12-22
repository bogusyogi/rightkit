import Foundation
import os
import XCTest
@testable import RightKitAudio

@MainActor
private final class FakeMonitorHost: RecordingMonitorHost {
    var isRecording = true
    var recordingSessionID: String? = "s1"
    var recordingStartedAt: Date? = Date()
    var meterReading: RecordingMeterReading? = RecordingMeterReading(
        sampleCount: 100, level: 0.5, elapsedMs: 0, heardSpeech: false, lastSpeechAt: nil)
    var leaseLost = false
    var stopFails = false
    var calls: [String] = []
    var levels: [Double] = []

    func renewOwnerLease() throws {
        if leaseLost { throw CocoaError(.fileWriteUnknown) }
    }
    func publishMicLevel(_ level: Double) { levels.append(level) }
    func persistMicLevel(_ level: Double) -> Bool { true }
    func warnRecordingLimit() { calls.append("warn") }
    func finishRecording(source: String) async { calls.append("finish:\(source)") }
    func stopRecording(source: String) async throws {
        calls.append("stop:\(source)")
        if stopFails { throw CocoaError(.fileWriteUnknown) }
    }
    func cancelRecording(source: String) async throws { calls.append("cancel:\(source)") }
}

@MainActor
final class RecordingMonitorTests: XCTestCase {
    private func makeMonitor(_ host: FakeMonitorHost, maxDuration: TimeInterval = 600) -> RecordingMonitor {
        let monitor = RecordingMonitor(
            policy: RecordingMonitorPolicy(maxDuration: maxDuration),
            logger: Logger(subsystem: "test", category: "monitor"),
            record: { _, _ in },
            sleep: { _ in })
        monitor.host = host
        return monitor
    }

    private func settle() async {
        try? await Task.sleep(nanoseconds: 200_000_000)
    }

    func testLostLeaseCancels() async {
        let host = FakeMonitorHost()
        host.leaseLost = true
        makeMonitor(host).tick()
        await settle()
        XCTAssertEqual(host.calls, ["cancel:owner_lease_lost"])
        XCTAssertTrue(host.levels.isEmpty)
    }

    func testStalledCaptureFinishes() async {
        let host = FakeMonitorHost()
        let monitor = makeMonitor(host)
        let start = Date()
        monitor.tick(now: start)
        monitor.tick(now: start.addingTimeInterval(7))
        await settle()
        XCTAssertEqual(host.calls, ["finish:capture_stalled"])
    }

    func testInitialSilenceCancelsOnce() async {
        let host = FakeMonitorHost()
        host.meterReading?.elapsedMs = 30_000
        let monitor = makeMonitor(host)
        monitor.tick()
        monitor.tick()
        await settle()
        XCTAssertEqual(host.calls, ["cancel:initial_silence"])
    }

    func testPostSpeechSilenceStopsAndCancelsOnlyIfStopFails() async {
        let host = FakeMonitorHost()
        host.stopFails = true
        host.meterReading?.heardSpeech = true
        host.meterReading?.lastSpeechAt = DispatchTime(uptimeNanoseconds: 1)
        let policy = RecordingMonitorPolicy(maxDuration: 600)
        XCTAssertEqual(
            policy.silenceDecision(elapsedMs: 90_000, heardSpeech: true,
                                   lastSpeechAt: DispatchTime(uptimeNanoseconds: 1),
                                   now: DispatchTime(uptimeNanoseconds: 61_000_000_001)),
            .stopAfterPostSpeechSilence)
        XCTAssertEqual(
            policy.silenceDecision(elapsedMs: 90_000, heardSpeech: true,
                                   lastSpeechAt: DispatchTime(uptimeNanoseconds: 1),
                                   now: DispatchTime(uptimeNanoseconds: 2)),
            .keepRecording)
        makeMonitor(host).tick()
        await settle()
        XCTAssertEqual(host.calls, ["stop:post_speech_silence", "cancel:post_speech_silence"])
    }

    func testDurationBackstopStops() async {
        let host = FakeMonitorHost()
        host.recordingStartedAt = Date(timeIntervalSinceNow: -601)
        makeMonitor(host).tick()
        await settle()
        XCTAssertEqual(host.calls, ["stop:duration_limit"])
    }

    func testLimitTimerWarnsThenStops() async {
        let host = FakeMonitorHost()
        let monitor = makeMonitor(host)
        monitor.scheduleRecordingLimit()
        await settle()
        XCTAssertEqual(host.calls, ["warn", "stop:duration_limit"])
    }

    func testLevelIsPublishedWhileRecording() {
        let host = FakeMonitorHost()
        makeMonitor(host).tick()
        XCTAssertEqual(host.levels, [0.5])
    }
}
