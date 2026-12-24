#if os(macOS)
import Foundation
import RightKitSystem

extension RightKitHostStats.Pressure {
    /// The band a memory reading under this pressure is drawn in; nil leaves it to the used share.
    public var band: UsageBand? {
        switch self {
        case .normal: .ample
        case .warning: .watch
        case .critical: .critical
        case .unknown: nil
        }
    }
}

extension UsageSnapshot {
    /// Which of two windows a reading leads with: `preferred` when there is one, with `base` second.
    public static func leading(base: String, preferred: String?) -> (headline: String, weekly: String?) {
        (preferred ?? base, preferred == nil ? nil : base)
    }
}

extension RightKitVolumeRoles {
    /// The volumes on a named device, in order, as drive health asks for them.
    public var drives: [(device: String, name: String, mount: String)] {
        ordered.compactMap { volume in
            volume.device.map { (device: $0, name: volume.name, mount: volume.mount.path) }
        }
    }

    /// One window a volume, with its drive's temperature, each followed by a window for the space macOS
    /// would free when that is worth saying. The host words both details.
    public func windows(
        id: (RightKitVolume) -> String, reclaimID: (String) -> String, temperatures: [String: String],
        detail: (RightKitVolume) -> String, reclaimDetail: (Int64) -> String
    ) -> [UsageLimitWindow] {
        ordered.flatMap { volume -> [UsageLimitWindow] in
            var window = UsageLimitWindow(
                id: id(volume), label: volume.name, usedFraction: volume.usedFraction, detail: detail(volume))
            window.trailingText = volume.device.flatMap { temperatures[$0] }
            guard let reclaimable = volume.reclaimable else { return [window] }
            return [window, UsageLimitWindow(id: reclaimID(window.id), label: "", detail: reclaimDetail(reclaimable))]
        }
    }
}
#endif
