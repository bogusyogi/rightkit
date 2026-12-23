import Foundation

/// What an uninstall confirmation says it will do.
public struct AppsUninstallSummary: Sendable, Equatable {
    public let appName: String
    public let totalBytes: Int64
    public let running: Bool
    public let adminCount: Int

    public init(appName: String, totalBytes: Int64, running: Bool, adminCount: Int) {
        self.appName = appName
        self.totalBytes = totalBytes
        self.running = running
        self.adminCount = adminCount
    }
}

/// How long ago an app was last used, in the steps the list shows.
public enum AppsLastUsed: Sendable, Equatable {
    case unknown
    case today
    case yesterday
    case days(Int)
    case months(Int)

    public init(_ epoch: Int64?) {
        guard let epoch else {
            self = .unknown
            return
        }
        let days = AppsRules.daysSince(epoch)
        if days <= 0 {
            self = .today
        } else if days == 1 {
            self = .yesterday
        } else if days < 60 {
            self = .days(days)
        } else {
            self = .months(days / 30)
        }
    }
}

/// The words a host supplies. The apps models hold no user-facing copy of their own.
public struct AppsCopy: Sendable {
    public let updateStarting: String
    public let openedInStore: String
    public let openedUpdater: String
    public let updatedByPackageManager: String
    public let updateLost: String
    /// The label and reason of the app's own bundle row.
    public let bundleLabel: String
    public let bundleReason: String
    /// Takes the app name and the number of picked items.
    public let confirmTitle: @Sendable (String, Int) -> String
    public let confirmMessage: @Sendable (AppsUninstallSummary) -> String
    public let confirmLabel: String

    public init(
        updateStarting: String,
        openedInStore: String,
        openedUpdater: String,
        updatedByPackageManager: String,
        updateLost: String,
        bundleLabel: String,
        bundleReason: String,
        confirmTitle: @escaping @Sendable (String, Int) -> String,
        confirmMessage: @escaping @Sendable (AppsUninstallSummary) -> String,
        confirmLabel: String
    ) {
        self.updateStarting = updateStarting
        self.openedInStore = openedInStore
        self.openedUpdater = openedUpdater
        self.updatedByPackageManager = updatedByPackageManager
        self.updateLost = updateLost
        self.bundleLabel = bundleLabel
        self.bundleReason = bundleReason
        self.confirmTitle = confirmTitle
        self.confirmMessage = confirmMessage
        self.confirmLabel = confirmLabel
    }
}
