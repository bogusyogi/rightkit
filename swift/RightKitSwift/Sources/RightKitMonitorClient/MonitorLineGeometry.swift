import Foundation

/// Where the points of a line chart fall in its plot.
public enum MonLineGeometry {
    /// The unbroken runs of `values`, a missing value ending a run. Heights are clamped to `low`...`top`
    /// and kept `line` points inside the plot. Without `positions` the values are spread evenly.
    public static func runs(_ values: [Double?], low: Double, top: Double, positions: [Double]?,
                            width: CGFloat, height: CGFloat, line: CGFloat) -> [[CGPoint]] {
        var out: [[CGPoint]] = []
        var run: [CGPoint] = []
        for (index, value) in values.enumerated() {
            guard let value else {
                if !run.isEmpty { out.append(run) }
                run = []
                continue
            }
            let across = positions?[index] ?? (values.count > 1 ? Double(index) / Double(values.count - 1) : 1)
            let up = top > low ? min(max((value - low) / (top - low), 0), 1) : 0
            run.append(CGPoint(
                x: CGFloat(across) * width,
                y: line + CGFloat(1 - up) * (height - line * 2)))
        }
        if !run.isEmpty { out.append(run) }
        return out
    }
}
