import Foundation

/// The words a host puts on Claude's readings. Read again for every reading, so a changed language applies.
public struct ClaudeUsageWording: Sendable {
    /// The row of a window kind such as `session`, `weekly_all` or `weekly_opus`.
    public let row: @Sendable (_ kind: String) -> String
    /// The row of a weekly window that counts one named model.
    public let weeklyModel: @Sendable (_ model: String) -> String
    public let spendLimit: String
    public let planRenewal: String
    public let planRenewalDetail: String
    public let noReading: String
    /// The row of another account whose window has reset since it was read.
    public let resetSinceRead: String
    /// Follows the name of an account that has never been read.
    public let neverRead: String
    public let nothingMetered: String
    public let noDesktopFigures: String
    /// Claude Code is signed in to another plan than Claude Desktop, whose figures are shown.
    public let otherLogin: @Sendable (_ loginPlan: String?, _ desktopPlan: String?) -> String

    public init(row: @escaping @Sendable (_ kind: String) -> String,
                weeklyModel: @escaping @Sendable (_ model: String) -> String,
                spendLimit: String, planRenewal: String, planRenewalDetail: String, noReading: String,
                resetSinceRead: String, neverRead: String, nothingMetered: String, noDesktopFigures: String,
                otherLogin: @escaping @Sendable (_ loginPlan: String?, _ desktopPlan: String?) -> String) {
        self.row = row
        self.weeklyModel = weeklyModel
        self.spendLimit = spendLimit
        self.planRenewal = planRenewal
        self.planRenewalDetail = planRenewalDetail
        self.noReading = noReading
        self.resetSinceRead = resetSinceRead
        self.neverRead = neverRead
        self.nothingMetered = nothingMetered
        self.noDesktopFigures = noDesktopFigures
        self.otherLogin = otherLogin
    }
}

extension ClaudeUsageResponse.Limit {
    func label(_ wording: ClaudeUsageWording) -> String {
        let named = scope?.model?.displayName?.trimmingCharacters(in: .whitespaces)
        if let named, !named.isEmpty {
            return kind.hasPrefix("weekly_") ? wording.weeklyModel(named) : named
        }
        return wording.row(kind)
    }
}

extension ClaudeUsageResponse {
    /// Whether the response names any window to show.
    var hasLimitWindows: Bool {
        limits?.contains { $0.resetsAt != nil } == true || fiveHour?.resetsAt != nil || sevenDay?.resetsAt != nil
            || spendWindow(label: "") != nil
    }

    func limitWindows(_ wording: ClaudeUsageWording) -> [UsageLimitWindow] {
        var windows = (limits ?? []).compactMap { limit -> UsageLimitWindow? in
            guard let resetsAt = limit.resetsAt else { return nil }
            return UsageLimitWindow(
                id: limit.kind,
                label: limit.label(wording),
                usedFraction: limit.percent / 100,
                resetsAt: resetsAt,
                duration: Self.duration(forKind: limit.kind)
            )
        }

        func merge(_ window: Window?, id: String, label: String) {
            guard let window, let resetsAt = window.resetsAt,
                  !windows.contains(where: { $0.id == id })
            else { return }
            windows.append(UsageLimitWindow(id: id, label: label,
                                            usedFraction: window.utilization / 100,
                                            resetsAt: resetsAt, duration: Self.duration(forKind: id)))
        }
        merge(fiveHour, id: "session", label: wording.row("session"))
        merge(sevenDay, id: "weekly_all", label: wording.row("weekly_all"))

        if let balance = spendWindow(label: wording.spendLimit) { windows.append(balance) }

        return windows.sorted(by: Self.displayOrder)
    }

    static func headlineID(for windows: [UsageLimitWindow]) -> String {
        if windows.contains(where: { $0.id == "session" }) { return "session" }
        if let balance = windows.first(where: { $0.money != nil }) { return balance.id }
        return "session"
    }

    private func spendWindow(label: String) -> UsageLimitWindow? {
        guard let spend, spend.enabled != false,
              let used = spend.used?.value,
              let limit = spend.limit?.value, limit > 0
        else { return nil }

        return UsageLimitWindow(
            id: "spend",
            label: label,
            usedFraction: used / limit,
            money: UsageMoneyBreakdown(
                currency: spend.limit?.currency ?? spend.used?.currency ?? "USD",
                spent: used,
                remaining: max(limit - used, 0)
            )
        )
    }

    static func displayOrder(_ a: UsageLimitWindow, _ b: UsageLimitWindow) -> Bool {
        func rank(_ id: String) -> Int {
            if id == "session" { return 0 }
            if id == "weekly_all" { return 1 }
            if id == "spend" { return 3 }
            return 2
        }
        let (ra, rb) = (rank(a.id), rank(b.id))
        return ra == rb ? a.id < b.id : ra < rb
    }
}

extension UsageLimitWindow {
    static func hasExpired(_ windows: [UsageLimitWindow], at now: Date) -> Bool {
        windows.contains { window in
            guard let resetsAt = window.resetsAt else { return false }
            return resetsAt <= now
        }
    }

    static func hasLive(_ windows: [UsageLimitWindow], at now: Date) -> Bool {
        windows.contains { window in
            guard let resetsAt = window.resetsAt else { return true }
            return resetsAt > now
        }
    }

    static func markingExpired(_ windows: [UsageLimitWindow], at now: Date, noReading: String) -> [UsageLimitWindow] {
        windows.map { window -> UsageLimitWindow in
            guard let resetsAt = window.resetsAt, resetsAt <= now else { return window }
            return UsageLimitWindow(id: window.id, group: window.group, label: window.label,
                                    detail: noReading, duration: window.duration)
        }
    }
}
