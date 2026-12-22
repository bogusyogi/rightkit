import Foundation

/// A synthesized sine tone: an exponential pitch glide under an exponential attack and release,
/// as 16-bit mono PCM WAV. Times are seconds, gains linear 0...1 and above zero.
public struct RightKitPillSweepTone: Sendable {
    public var sampleRate: Int
    public var duration: Double
    public var startFrequency, endFrequency, sweepDuration: Double
    public var attackDuration, releaseDuration: Double
    public var floorGain, peakGain, tailGain: Double

    public init(
        sampleRate: Int = 44_100, duration: Double,
        startFrequency: Double, endFrequency: Double, sweepDuration: Double,
        attackDuration: Double, releaseDuration: Double,
        floorGain: Double, peakGain: Double, tailGain: Double
    ) {
        self.sampleRate = sampleRate
        self.duration = duration
        self.startFrequency = startFrequency
        self.endFrequency = endFrequency
        self.sweepDuration = sweepDuration
        self.attackDuration = attackDuration
        self.releaseDuration = releaseDuration
        self.floorGain = floorGain
        self.peakGain = peakGain
        self.tailGain = tailGain
    }

    public func wavData() -> Data {
        let frameCount = Int(Double(sampleRate) * duration)
        let payloadSize = frameCount * MemoryLayout<Int16>.size
        var data = Data("RIFF".utf8)
        Self.append(UInt32(36 + payloadSize), to: &data)
        data.append(Data("WAVEfmt ".utf8))
        Self.append(UInt32(16), to: &data)
        Self.append(UInt16(1), to: &data)
        Self.append(UInt16(1), to: &data)
        Self.append(UInt32(sampleRate), to: &data)
        Self.append(UInt32(sampleRate * 2), to: &data)
        Self.append(UInt16(2), to: &data)
        Self.append(UInt16(16), to: &data)
        data.append(Data("data".utf8))
        Self.append(UInt32(payloadSize), to: &data)

        var phase = 0.0
        for frame in 0..<frameCount {
            let time = Double(frame) / Double(sampleRate)
            let frequencyProgress = min(1, time / sweepDuration)
            let frequency = startFrequency * pow(endFrequency / startFrequency, frequencyProgress)
            let gain: Double
            if time <= attackDuration {
                gain = floorGain * pow(peakGain / floorGain, time / attackDuration)
            } else {
                gain = peakGain * pow(tailGain / peakGain, min(1, (time - attackDuration) / releaseDuration))
            }
            let sample = Int16(max(-1, min(1, sin(phase) * gain)) * Double(Int16.max))
            Self.append(UInt16(bitPattern: sample), to: &data)
            phase += 2 * Double.pi * frequency / Double(sampleRate)
        }
        return data
    }

    private static func append<T: FixedWidthInteger>(_ value: T, to data: inout Data) {
        var littleEndian = value.littleEndian
        withUnsafeBytes(of: &littleEndian) { data.append(contentsOf: $0) }
    }
}
