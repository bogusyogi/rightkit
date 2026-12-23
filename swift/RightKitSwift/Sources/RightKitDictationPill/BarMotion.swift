#if os(macOS)
import Foundation
import RightKitOverlay

/// Every constant of the level-bar motion; the host supplies all of them. The level shaping,
/// envelope, flutter, smoothing and sweep are those of `bars.rs` in `rightkit-dictation-pill`.
/// Breathing and frame timing differ from it: here a quiet input adds a swell on top of the live
/// target, and the smoothing factors apply once per call.
public struct RightKitPillBarTunings: Sendable, Equatable {
    /// Live level shaping: `pow(max(0, (level - floor) / range), exponent)`.
    public var levelFloor, levelRange, levelExponent: Double
    /// Envelope across the row: `base + gain * pow(sin(position * pi), exponent)`.
    public var envelopeBase, envelopeGain, envelopeExponent: Double
    /// Flutter on a live level: rate `base + step * (i % mod)`, phase `phaseStep * i`.
    public var flutterRateBase, flutterRateStep: Double
    public var flutterRateMod: Int
    public var flutterPhaseStep, flutterDepth: Double
    /// Lowest target of a recording bar before breathing.
    public var slotFloor: Double
    /// Smoothing factors when rising and when falling.
    public var riseK, fallK: Double
    /// Breathing period of bar `i`: `min...max`, spread by `(i * mul) % mod`.
    public var breathPeriodMin, breathPeriodMax: Double
    public var breathPeriodMul, breathPeriodMod: Int
    /// Phase offset per bar, in radians.
    public var breathPhaseStep: Double
    public var breathAmplitude: Double
    /// The shaped level at which breathing has faded out.
    public var breathFadeLevel: Double
    /// Processing sweep: `floor + gain * pow((sin(now * rate - i * phaseStep) + 1) / 2, exponent)`.
    public var sweepRate, sweepPhaseStep, sweepFloor, sweepGain, sweepExponent: Double
    /// Every processing bar under reduce motion.
    public var reducedMotionSweepHeight: Double

    public init(
        levelFloor: Double, levelRange: Double, levelExponent: Double,
        envelopeBase: Double, envelopeGain: Double, envelopeExponent: Double,
        flutterRateBase: Double, flutterRateStep: Double, flutterRateMod: Int,
        flutterPhaseStep: Double, flutterDepth: Double,
        slotFloor: Double, riseK: Double, fallK: Double,
        breathPeriodMin: Double, breathPeriodMax: Double, breathPeriodMul: Int, breathPeriodMod: Int,
        breathPhaseStep: Double, breathAmplitude: Double, breathFadeLevel: Double,
        sweepRate: Double, sweepPhaseStep: Double, sweepFloor: Double, sweepGain: Double,
        sweepExponent: Double, reducedMotionSweepHeight: Double
    ) {
        self.levelFloor = levelFloor
        self.levelRange = levelRange
        self.levelExponent = levelExponent
        self.envelopeBase = envelopeBase
        self.envelopeGain = envelopeGain
        self.envelopeExponent = envelopeExponent
        self.flutterRateBase = flutterRateBase
        self.flutterRateStep = flutterRateStep
        self.flutterRateMod = flutterRateMod
        self.flutterPhaseStep = flutterPhaseStep
        self.flutterDepth = flutterDepth
        self.slotFloor = slotFloor
        self.riseK = riseK
        self.fallK = fallK
        self.breathPeriodMin = breathPeriodMin
        self.breathPeriodMax = breathPeriodMax
        self.breathPeriodMul = breathPeriodMul
        self.breathPeriodMod = breathPeriodMod
        self.breathPhaseStep = breathPhaseStep
        self.breathAmplitude = breathAmplitude
        self.breathFadeLevel = breathFadeLevel
        self.sweepRate = sweepRate
        self.sweepPhaseStep = sweepPhaseStep
        self.sweepFloor = sweepFloor
        self.sweepGain = sweepGain
        self.sweepExponent = sweepExponent
        self.reducedMotionSweepHeight = reducedMotionSweepHeight
    }

    /// One frame for `RightKitPillViews.barLevels`: the sweep while processing, the live bars
    /// otherwise. Returns as many values as `previous`.
    public func levels(
        mode: RightKitPillMode, level: Double, now: Double, previous: [Double], reduceMotion: Bool
    ) -> [Double] {
        mode == .processing
            ? processingLevels(count: previous.count, now: now, reduceMotion: reduceMotion)
            : recordingLevels(level: level, now: now, previous: previous, reduceMotion: reduceMotion)
    }

    public func processingLevels(count: Int, now: Double, reduceMotion: Bool) -> [Double] {
        (0..<max(0, count)).map { index in
            guard !reduceMotion else { return reducedMotionSweepHeight }
            let phase = now * sweepRate - Double(index) * sweepPhaseStep
            return sweepFloor + sweepGain * pow((sin(phase) + 1) / 2, sweepExponent)
        }
    }

    public func recordingLevels(level: Double, now: Double, previous: [Double], reduceMotion: Bool) -> [Double] {
        let base = pow(max(0, (level - levelFloor) / levelRange), levelExponent)
        let breathWeight = reduceMotion ? 0 : max(0, 1 - base / breathFadeLevel)
        let last = Double(max(1, previous.count - 1))
        return previous.enumerated().map { index, previous in
            let position = Double(index) / last
            // sin(pi) can round below zero, where a fractional power is not a number.
            let envelope = envelopeBase + envelopeGain * pow(max(0, sin(position * .pi)), envelopeExponent)
            let flutter = base > 0
                ? sin(now * (flutterRateBase + Double(index % flutterRateMod) * flutterRateStep)
                    + Double(index) * flutterPhaseStep) * flutterDepth
                : 0
            var target = min(1, max(slotFloor, base * envelope + flutter * base))
            if breathWeight > 0 {
                let spread = Double((index * breathPeriodMul) % breathPeriodMod) / Double(max(1, breathPeriodMod - 1))
                let period = breathPeriodMin + (breathPeriodMax - breathPeriodMin) * spread
                let swell = 0.5 + 0.5 * sin(2 * .pi * now / period + Double(index) * breathPhaseStep)
                target += breathWeight * breathAmplitude * envelope * swell
            }
            return previous + (target - previous) * (target > previous ? riseK : fallK)
        }
    }
}
#endif
