import Foundation

public extension RecordingActivityPhase {
    /// The phase a Live Activity shows: an idle recorder reads as ready.
    var displayed: RecordingActivityPhase { self == .idle ? .ready : self }
}

/// Geometry of a still waveform: taller in the middle, with a fixed ripple.
public enum StaticWaveformGeometry {
    public static func barWidth(availableWidth: CGFloat, barCount: Int, spacing: CGFloat) -> CGFloat {
        guard barCount > 0 else { return 0 }
        let free = max(0, availableWidth - spacing * CGFloat(barCount - 1))
        return max(1, free / CGFloat(barCount))
    }

    public static func barHeight(index: Int, barCount: Int, maxHeight: CGFloat) -> CGFloat {
        guard maxHeight > 0 else { return 3 }
        let mid = Double(barCount - 1) / 2
        let centerWeight = 1.0 - (abs(Double(index) - mid) / max(mid, 1)) * 0.42
        let envelope = 0.74 + 0.26 * sin(Double(index) * 2.4 + 1.3)
        return max(3, CGFloat(centerWeight * envelope * 0.72) * maxHeight)
    }
}
