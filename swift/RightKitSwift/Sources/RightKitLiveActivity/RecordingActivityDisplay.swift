import Foundation

public extension RecordingActivityPhase {
    /// The phase a Live Activity shows: an idle recorder reads as ready.
    var displayed: RecordingActivityPhase { self == .idle ? .ready : self }
}

/// Geometry of a still waveform. The shape of its bars is the host's.
public enum StaticWaveformGeometry {
    public static func barWidth(availableWidth: CGFloat, barCount: Int, spacing: CGFloat) -> CGFloat {
        guard barCount > 0 else { return 0 }
        let free = max(0, availableWidth - spacing * CGFloat(barCount - 1))
        return max(1, free / CGFloat(barCount))
    }
}
