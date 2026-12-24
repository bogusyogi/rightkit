import Foundation
import RightKitEngineClient

/// Keeps the drive health of a set of volumes. A reader gets what is known now; the engine is asked in
/// the background, again after `interval`, or after `emptyRetry` while nothing is known yet.
public actor StorageHealthWatch {
    private let link: @Sendable () async -> HostEngineLink
    private let enabled: @Sendable () -> Bool
    private let interval: TimeInterval
    private let emptyRetry: TimeInterval
    private var cached: StorageHealthReport?
    private var cachedMounts: [String] = []
    private var attemptedAt: Date?
    private var refreshing = false

    public init(
        link: @escaping @Sendable () async -> HostEngineLink, enabled: @escaping @Sendable () -> Bool,
        interval: TimeInterval = 300, emptyRetry: TimeInterval = 45
    ) {
        self.link = link
        self.enabled = enabled
        self.interval = interval
        self.emptyRetry = emptyRetry
    }

    /// The last report, or nil while the watch is off or nothing came back yet.
    public func report(mounts: [String]) -> StorageHealthReport? {
        refreshIfNeeded(mounts: mounts)
        return cached
    }

    private func refreshIfNeeded(mounts: [String]) {
        guard enabled() else {
            cached = nil
            attemptedAt = nil
            return
        }
        guard !refreshing else { return }
        let now = Date()
        if mounts == cachedMounts, let attemptedAt, now.timeIntervalSince(attemptedAt) < interval {
            return
        }
        refreshing = true
        attemptedAt = now
        cachedMounts = mounts
        Task { await self.refresh(mounts: mounts) }
    }

    private func refresh(mounts: [String]) async {
        let report = await ask(mounts: mounts)
        refreshing = false
        if let report {
            cached = report
        } else if cached == nil {
            attemptedAt = Date(timeIntervalSinceNow: emptyRetry - interval)
        }
    }

    private func ask(mounts: [String]) async -> StorageHealthReport? {
        guard let params = try? JSONEncoder().encode(StorageMountsParams(mounts: mounts)),
              let raw = try? await link().call("drive_health", params: params)
        else { return nil }
        return try? JSONDecoder().decode(StorageHealthReport.self, from: raw)
    }
}

extension StorageHealthReport {
    /// The card of each mount, in order. `leads` is false for a further volume of a disk already listed.
    public func cards(on mounts: [String]) -> [(card: StorageDriveCard, leads: Bool)?] {
        var seen = Set<String>()
        return mounts.map { mount in
            guard let card = drives.first(where: { $0.mount == mount }) else { return nil }
            return (card, seen.insert(card.diskKey).inserted)
        }
    }
}

extension StorageDriveCard {
    /// The disk, or the mount when the disk is not known.
    public var diskKey: String { disk ?? mount }

    /// The present temperature; nil when the drive answers no health query.
    public var currentTemperature: Double? { status == "unavailable" ? nil : latest?.temperature_c }
}
