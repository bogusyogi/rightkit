#if os(macOS)
import Foundation

extension ClipRetention {
    /// Plans retention from the engine's limits.
    public static func plan(items: [ClipItem], thumbs: [String: Int], settings: ClipEngineSettings, now: Double) -> Plan {
        let limits = Limits(
            maxItems: settings.maxItems, maxMB: settings.maxMB,
            maxAgeDays: settings.maxAgeDays, screenshotHours: settings.screenshotHours)
        return plan(items: items, thumbs: thumbs, limits: limits, now: now)
    }
}
#endif
