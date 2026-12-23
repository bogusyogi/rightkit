#if os(macOS)
import Foundation

public enum ClipRetention {
    public static let screenshotLaneBytes = 100 * 1024 * 1024

    public struct Limits: Sendable {
        public var maxItems: Int
        public var maxMB: Int
        public var maxAgeDays: Int
        public var screenshotHours: Int

        public init(maxItems: Int, maxMB: Int, maxAgeDays: Int, screenshotHours: Int) {
            self.maxItems = maxItems
            self.maxMB = maxMB
            self.maxAgeDays = maxAgeDays
            self.screenshotHours = screenshotHours
        }
    }

    public struct Plan: Sendable {
        public var evict: Set<String> = []
        public var protectedOverCap: Int?
    }

    public static func plan(items: [ClipItem], thumbs: [String: Int], limits: Limits, now: Double) -> Plan {
        let maxItems = max(1, limits.maxItems)
        let maxBytes = max(1, limits.maxMB) * 1024 * 1024
        let days = max(0, limits.maxAgeDays)
        let hours = max(0, limits.screenshotHours)

        func bytes(_ item: ClipItem) -> Int { item.size + (thumbs[item.id] ?? 0) }

        var evict = Set<String>()
        for item in items where !item.isProtected {
            switch item.lane {
            case .main:
                if days > 0, now - item.lastUsedAt > Double(days) * 86_400 { evict.insert(item.id) }
            case .screenshot:
                if hours > 0, now - item.lastUsedAt > Double(hours) * 3_600 { evict.insert(item.id) }
            }
        }

        func oldest(_ lane: ClipLane?) -> [ClipItem] {
            items.filter { !evict.contains($0.id) && !$0.isProtected && (lane == nil || $0.lane == lane) }
                .sorted { $0.lastUsedAt < $1.lastUsedAt }
        }

        let mainCount = items.filter { $0.lane == .main && !$0.isProtected && !evict.contains($0.id) }.count
        if mainCount > maxItems {
            for item in oldest(.main).prefix(mainCount - maxItems) { evict.insert(item.id) }
        }

        var laneBytes = items.filter { $0.lane == .screenshot && !evict.contains($0.id) }
            .reduce(0) { $0 + bytes($1) }
        if laneBytes > screenshotLaneBytes {
            for item in oldest(.screenshot) {
                guard laneBytes > screenshotLaneBytes else { break }
                evict.insert(item.id)
                laneBytes -= bytes(item)
            }
        }

        var total = items.filter { !evict.contains($0.id) }.reduce(0) { $0 + bytes($1) }
        if total > maxBytes {
            for item in oldest(nil) {
                guard total > maxBytes else { break }
                evict.insert(item.id)
                total -= bytes(item)
            }
        }

        let kept = items.filter { $0.isProtected }.reduce(0) { $0 + bytes($1) }
        return Plan(evict: evict, protectedOverCap: kept > maxBytes ? kept : nil)
    }
}
#endif
