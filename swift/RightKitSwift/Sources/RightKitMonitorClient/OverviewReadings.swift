import RightKitHub

/// What the usage card has to show.
public enum OvUsageState: Equatable, Sendable {
    case notchDown, reading, empty, accounts
}

/// What the overview knows about updates of the installed apps.
public enum OvUpdateState: Equatable, Sendable {
    case reading, notChecked, none
    case available(Int)
}

extension OverviewModel {
    public var lead: OvLead {
        OvLead.choose(
            hasStatus: status != nil, memory: memLevel, cpu: cpuLevel, disk: diskLevel, swapBusy: swapBusy,
            canClear: canGo > 0, cleanupScanned: cleanup.value != nil, hasUpdates: updatesAvailable > 0)
    }

    public var swap: MonSwap { MonSwap(used: swapUsed, total: swapTotal) }

    /// The recent samples as a chart series.
    public func series(_ pick: (MonSample) -> Double?) -> HubSeries {
        HubSeries(
            capacity: max(2, recent.count),
            samples: recent.map { HubSample(time: $0.time, value: pick($0)) })
    }

    /// The recent samples and the top of their axis, or nil when none of them has a value.
    public func trend(floor: Double, _ pick: (MonSample) -> Double?) -> (series: HubSeries, top: Double)? {
        guard recent.contains(where: { pick($0) != nil }) else { return nil }
        let series = self.series(pick)
        return (series, max(floor, series.samples.compactMap { $0.value }.max() ?? 0))
    }

    public var usageState: OvUsageState {
        notchDown ? .notchDown : !notchRead ? .reading : connectedAccounts.isEmpty ? .empty : .accounts
    }

    /// Whether the installed apps were listed; nil while the saved list is read.
    public var appsListed: Bool? { apps.isReading ? nil : apps.value?.savedAt != nil }

    public var updateState: OvUpdateState {
        if updates.isReading { return .reading }
        if updatesAvailable > 0 { return .available(updatesAvailable) }
        return updates.value?.checkedAt == nil ? .notChecked : .none
    }
}
