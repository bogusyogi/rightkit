import Foundation

public enum WatchCaptureMeter {
    public static func level(powerDB: Float) -> Double {
        guard powerDB.isFinite else { return 0 }
        return min(1, max(0, (Double(powerDB) + 60) / 54))
    }

    public static func levels(level: Double, count: Int = 17) -> [Double] {
        guard count > 0 else { return [] }
        let energy = level.isFinite ? min(1, max(0, level)) : 0
        let middle = Double(count - 1) / 2
        return (0..<count).map { index in
            let envelope = 1 - 0.35 * abs(Double(index) - middle) / max(1, middle)
            return energy * envelope
        }
    }

    public static func barHeight(level: Double) -> Double {
        guard level.isFinite else { return 3 }
        return 3 + 21 * min(1, max(0, level))
    }
}
