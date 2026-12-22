#if os(macOS)
import Foundation
import XCTest
@testable import RightKitDictationPill

final class ProcessHostTests: XCTestCase {
    func testWireKindsDecodeOnlyTheHostsNumbers() {
        let kinds = RightKitPillWireKinds(
            hide: 0, idle: 1, recording: 2, level: 3, processing: 4, statusDone: 5, status: 6, error: 7)
        XCTAssertEqual(kinds.event(kind: 3, level: 0.5, label: nil), .level(0.5))
        XCTAssertEqual(kinds.event(kind: 7, level: 0, label: "x"), .error(label: "x"))
        XCTAssertNil(kinds.event(kind: 8, level: 0, label: nil))
    }

    func testBoundedCStringRefusesOverLongAndNull() {
        "abcd".withCString {
            XCTAssertEqual(rightKitBoundedCString($0, maxBytes: 4), "abcd")
            XCTAssertNil(rightKitBoundedCString($0, maxBytes: 3))
        }
        XCTAssertNil(rightKitBoundedCString(nil, maxBytes: 4))
    }

    func testLifecycleTokenIsStaleAfterReopen() throws {
        let lifecycle = RightKitPillLifecycle()
        let token = try XCTUnwrap(lifecycle.token())
        lifecycle.close()
        XCTAssertNil(lifecycle.token())
        lifecycle.open()
        XCTAssertFalse(lifecycle.isCurrent(token))
    }

    func testSoundSettingsReadTheHostsKeys() {
        func decode(_ json: String) -> RightKitPillSoundSettings? {
            RightKitPillSoundSettings.decode(Data(json.utf8), enabledKey: "on", volumeKey: "vol")
        }
        XCTAssertEqual(decode(#"{"on":true,"vol":25}"#), .init(enabled: true, volumePercent: 25))
        XCTAssertEqual(decode("{}"), .init(enabled: false, volumePercent: nil))
        XCTAssertNil(decode(#"{"on":"yes"}"#))
    }

    func testSweepToneIsAWellFormedWAV() {
        let data = RightKitPillSweepTone(
            sampleRate: 1_000, duration: 0.5, startFrequency: 100, endFrequency: 200, sweepDuration: 0.2,
            attackDuration: 0.1, releaseDuration: 0.3, floorGain: 0.01, peakGain: 0.05, tailGain: 0.001
        ).wavData()
        XCTAssertEqual(data.count, 44 + 500 * 2)
        XCTAssertEqual(data.prefix(4), Data("RIFF".utf8))
    }
}
#endif
