import XCTest
@testable import RightKitAudio

final class CaptureMeterTests: XCTestCase {
    func testStallReportsOnceTheCountStopsGrowing() {
        var detector = CaptureStallDetector(timeout: 6)
        let start = Date(timeIntervalSince1970: 0)
        XCTAssertNil(detector.observe(sampleCount: 100, now: start))
        XCTAssertNil(detector.observe(sampleCount: 100, now: start.addingTimeInterval(5)))
        XCTAssertEqual(detector.observe(sampleCount: 100, now: start.addingTimeInterval(6)), 6)
        XCTAssertNil(detector.observe(sampleCount: 100, now: start.addingTimeInterval(7)))
    }

    @MainActor
    func testMeterSmoothsAndSkipsSmallMoves() {
        let meter = MicrophoneLevelMeter()
        XCTAssertEqual(meter.step(raw: 1, current: 0), 0.55)
        XCTAssertNil(meter.step(raw: 0.55, current: 0.55))
    }
}
