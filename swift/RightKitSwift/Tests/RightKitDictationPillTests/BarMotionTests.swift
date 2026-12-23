#if os(macOS)
import XCTest
@testable import RightKitDictationPill

final class BarMotionTests: XCTestCase {
    // The shared constants have the values `bars.rs` hosts pass as `BarTunings`.
    private let tunings = RightKitPillBarTunings(
        levelFloor: 0.09, levelRange: 0.91, levelExponent: 0.72,
        envelopeBase: 0.30, envelopeGain: 0.70, envelopeExponent: 0.72,
        flutterRateBase: 8.4, flutterRateStep: 0.62, flutterRateMod: 5,
        flutterPhaseStep: 1.41, flutterDepth: 0.22,
        slotFloor: 0.08, riseK: 0.58, fallK: 0.22,
        breathPeriodMin: 0.9, breathPeriodMax: 1.3, breathPeriodMul: 7, breathPeriodMod: 5,
        breathPhaseStep: 0.9, breathAmplitude: 0.30, breathFadeLevel: 0.06,
        sweepRate: 5.6, sweepPhaseStep: 0.48, sweepFloor: 0.18, sweepGain: 0.82,
        sweepExponent: 2.8, reducedMotionSweepHeight: 0.34
    )
    private let zeros = [Double](repeating: 0, count: 25)

    func testSilenceBreathesOnTopOfTheFloor() {
        let bars = tunings.recordingLevels(level: 0, now: 0, previous: zeros, reduceMotion: false)
        XCTAssertEqual(bars.count, 25)
        XCTAssertEqual(bars[0], (0.08 + 0.30 * 0.30 * 0.5) * 0.58, accuracy: 1e-12)
    }

    func testLiveLevelRisesAndSilenceFalls() {
        let loud = tunings.recordingLevels(level: 1, now: 0, previous: zeros, reduceMotion: false)
        XCTAssertEqual(loud[0], 0.30 * 0.58, accuracy: 1e-12)
        XCTAssertEqual(loud[24], (0.30 + sin(24 * 1.41) * 0.22) * 0.58, accuracy: 1e-9)
        let falling = tunings.recordingLevels(
            level: 0, now: 0, previous: [Double](repeating: 1, count: 25), reduceMotion: true)
        XCTAssertEqual(falling[12], 1 + (0.08 - 1) * 0.22, accuracy: 1e-12)
    }

    func testProcessingSweepAndItsReducedForm() {
        let sweep = tunings.levels(mode: .processing, level: 0, now: 0, previous: zeros, reduceMotion: false)
        XCTAssertEqual(sweep.count, 25)
        XCTAssertEqual(sweep[0], 0.18 + 0.82 * pow(0.5, 2.8), accuracy: 1e-12)
        XCTAssertEqual(tunings.processingLevels(count: 3, now: 9, reduceMotion: true), [0.34, 0.34, 0.34])
    }
}
#endif
