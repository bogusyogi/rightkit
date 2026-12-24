import Foundation

/// What the app list has to show in place of, or as, its rows.
public enum AppsListState: Sendable {
    /// Nothing is listed yet and the list is still being read.
    case reading
    case noApps
    /// Apps are listed, but none passes the search and filter.
    case noMatch(canClear: Bool)
    /// `largest` is the size the row bars are drawn against, at least 1.
    case rows([AppsAPI.Entry], largest: Int64)

    public init(apps: [AppsAPI.Entry], shown: [AppsAPI.Entry], refreshing: Bool, loaded: Bool, filtered: Bool) {
        if apps.isEmpty {
            self = refreshing || !loaded ? .reading : .noApps
        } else if shown.isEmpty {
            self = .noMatch(canClear: filtered)
        } else {
            self = .rows(shown, largest: max(1, shown.map(\.sizeBytes).max() ?? 1))
        }
    }
}

/// What an app's update column offers. A running or finished job comes before what the last check found.
public enum AppsUpdateControl: Sendable {
    case job(AppsUpdateJob)
    case available(latestVersion: String?)
    case appStore
    case hidden

    public init(update: AppsAPI.Update?, job: AppsUpdateJob?) {
        if let job {
            self = .job(job)
        } else if let update, update.state == "available" {
            self = .available(latestVersion: update.latestVersion)
        } else if let update, update.state == "app_store" {
            self = .appStore
        } else {
            self = .hidden
        }
    }
}

extension AppsRules {
    public static func totalBytes(_ apps: [AppsAPI.Entry]) -> Int64 {
        apps.reduce(0) { $0 + $1.sizeBytes }
    }

    /// Uninstall is offered once the leftovers are read, something is picked and no uninstall is running.
    public static func canUninstall(busy: Bool, loading: Bool, pickedCount: Int) -> Bool {
        !(busy || loading || pickedCount == 0)
    }
}

extension AppDetailModel {
    public var canUninstall: Bool {
        AppsRules.canUninstall(busy: busy, loading: status == .loading, pickedCount: pickedVisible.count)
    }
}

extension AppsModel {
    /// The size of the apps the search and filter leave on screen.
    public var shownBytes: Int64 { AppsRules.totalBytes(shown) }

    public var listState: AppsListState {
        AppsListState(apps: apps, shown: shown, refreshing: refreshing, loaded: loaded, filtered: isFiltered)
    }
}
