import Foundation
import Observation
import RightKitEngineClient

/// The inbox filters the engine lists by state. The host words each one.
public enum InboxFilter: String, CaseIterable, Sendable {
    case active
    case dismissed
    case handled
    case expired
    case all
}

/// The snooze length rules. The hub words each choice and passes its seconds in.
public enum InboxSnoozeRules {
    /// Seconds from `now` to 8:00 the next morning, never less than a minute.
    public static func untilTomorrowMorning(now: Date = Date()) -> Int {
        let calendar = Calendar.current
        guard let tomorrow = calendar.date(byAdding: .day, value: 1, to: now),
              let morning = calendar.date(bySettingHour: 8, minute: 0, second: 0, of: tomorrow)
        else { return 86_400 }
        return max(60, Int(morning.timeIntervalSince(now)))
    }
}

/// How long a finding can sleep. The host words each choice.
public enum InboxSnoozeChoice: CaseIterable, Identifiable, Sendable {
    case hour
    case tomorrow
    case nextWeek

    public var id: Self { self }

    public func seconds(now: Date = Date()) -> Int {
        switch self {
        case .hour: return 3600
        case .tomorrow: return InboxSnoozeRules.untilTomorrowMorning(now: now)
        case .nextWeek: return 7 * 86_400
        }
    }
}

/// Why the engine refused an inbox call, for the codes that need their own words.
public enum InboxRefusal: Sendable, Equatable {
    case actionsOff
    case notAcceptedHere
    case notOpen
    case alreadyDone

    public init?(code: String) {
        switch code {
        case "agent_actions_off": self = .actionsOff
        case "chat_locked", "chat_unidentified": self = .notAcceptedHere
        case "not_open": self = .notOpen
        case "already_done": self = .alreadyDone
        default: return nil
        }
    }
}

/// What the assistant's mail loop is doing, the first cause that stops it before its last result.
public enum InboxLoopState: Sendable, Equatable {
    case notBuilt
    case off
    case notReady
    case signInAgain
    case mailNotBuilt
    case agentOff
    case agentNotSignedIn
    case dailyLimit(Int)
    case failed(String)
    case waitingForFirstLook
    case looked(at: Int64)
}

extension AssistStatus {
    /// - Parameter defaultDailyLimit: The daily model calls an engine that sends no limit allows.
    public func loopState(defaultDailyLimit: Int) -> InboxLoopState {
        if !built { return .notBuilt }
        if !enabled { return .off }
        if !ready { return .notReady }
        switch lastError {
        case "google_sign_in_again"?: return .signInAgain
        case "google_not_built"?: return .mailNotBuilt
        case "agent_off"?: return .agentOff
        case "agent_not_signed_in"?: return .agentNotSignedIn
        case "daily_cap"?: return .dailyLimit(modelCallsMax ?? defaultDailyLimit)
        case nil: return lastOkAt > 0 ? .looked(at: lastOkAt) : .waitingForFirstLook
        case let other?: return .failed(other)
        }
    }
}

/// The sentences the inbox model hands the host. The host owns the wording and the mapping of
/// engine codes to words; the model only decides when each one is needed.
public struct InboxWording: Sendable {
    /// The words for a failed engine call, from the engine's code and message.
    public let friendlyError: @Sendable (any Error) -> String
    /// The words for an error that is not an engine failure.
    public let describe: @Sendable (any Error) -> String
    /// The notice shown when an action starts, given the action's label.
    public let startedNotice: @Sendable (String) -> String

    public init(
        friendlyError: @escaping @Sendable (any Error) -> String,
        describe: @escaping @Sendable (any Error) -> String,
        startedNotice: @escaping @Sendable (String) -> String
    ) {
        self.friendlyError = friendlyError
        self.describe = describe
        self.startedNotice = startedNotice
    }
}

/// The reply of an action call. The model reads no field of it, so any JSON value is accepted.
private struct InboxAnswer: Decodable, Sendable {
    init(from decoder: any Decoder) throws {
        _ = try decoder.singleValueContainer()
    }
}

/// The inbox state: the filtered findings, the assistant status, the standing schedules, rules and
/// owner addresses, and the actions on each. Every engine call goes through `engine`.
@MainActor
@Observable
public final class InboxModel {
    private let engine: any EngineClient
    private let wording: InboxWording

    public private(set) var filter: InboxFilter = .active
    public private(set) var items: [InboxItem] = []
    public private(set) var truncated = false
    public private(set) var loaded = false
    public private(set) var error: String?
    public private(set) var status: AssistStatus?
    public private(set) var statusError: String?
    public private(set) var busyID: String?
    public private(set) var notice: String?
    public var snoozingID: String?

    public private(set) var schedules: [ScheduleRow] = []
    public private(set) var rules: [RuleRow] = []
    public private(set) var logOnlyRuleIDs: Set<String> = []
    public private(set) var ownerAddresses: [String] = []
    public private(set) var standingError: String?
    public private(set) var standingBusy: String?
    public var typedAddress = ""

    public static let refreshSeconds = 5

    private var latest = 0

    public init(engine: any EngineClient, wording: InboxWording) {
        self.engine = engine
        self.wording = wording
    }

    public func load() async {
        await refresh()
    }

    public func run(initialLoad: Bool) async {
        if initialLoad { await refresh() }
        while !Task.isCancelled {
            try? await Task.sleep(for: .seconds(Self.refreshSeconds))
            if Task.isCancelled { break }
            await refresh()
        }
    }

    public func refresh() async {
        latest += 1
        let ticket = latest
        let asked = filter
        do {
            let answer = try await engine.call(
                "inbox.list", InboxListParams(state: asked.rawValue, limit: 100),
                as: InboxList.self, timeout: .seconds(15))
            if ticket == latest {
                items = answer.items
                truncated = answer.truncated
                error = nil
                loaded = true
            }
        } catch {
            if ticket == latest {
                items = []
                self.error = wording.friendlyError(error)
                loaded = true
            }
        }
        do {
            let answered = try await engine.call(
                "assist.status", EngineEmpty(), as: AssistStatus.self, timeout: .seconds(10))
            if ticket == latest {
                status = answered
                statusError = nil
            }
        } catch {
            if ticket == latest {
                status = nil
                statusError = wording.friendlyError(error)
            }
        }
        await refreshStanding()
    }

    private func refreshStanding() async {
        schedules = (try? await engine.call("schedule.list", EngineEmpty(), as: ScheduleList.self, timeout: .seconds(10)))?.schedules ?? []
        let ruleList = try? await engine.call("rule.list", EngineEmpty(), as: RuleList.self, timeout: .seconds(10))
        rules = ruleList?.rules ?? []
        logOnlyRuleIDs = Set(ruleList?.logOnly ?? [])
        ownerAddresses = (try? await engine.call("assist.owner_list", EngineEmpty(), as: OwnerAddresses.self, timeout: .seconds(10)))?.addresses ?? []
    }

    public func show(_ next: InboxFilter) async {
        guard next != filter else { return }
        filter = next
        loaded = false
        await refresh()
    }

    private func run(_ item: InboxItem, done: String? = nil, _ work: () async throws -> Void) async {
        busyID = item.id
        snoozingID = nil
        notice = nil
        do {
            try await work()
            error = nil
            if let done { notice = done }
        } catch {
            self.error = wording.friendlyError(error)
        }
        busyID = nil
        await refresh()
    }

    public func act(_ item: InboxItem, _ action: InboxAction) async {
        let engine = engine
        await run(item, done: wording.startedNotice(action.label)) {
            _ = try await engine.call(
                "inbox.act", InboxActParams(id: item.id, action: action.id),
                as: InboxAnswer.self, timeout: .seconds(30))
        }
    }

    /// Snoozes an item for `seconds`.
    public func snooze(_ item: InboxItem, seconds: Int) async {
        let engine = engine
        await run(item) {
            _ = try await engine.call(
                "inbox.snooze", InboxSnoozeParams(id: item.id, forSeconds: seconds),
                as: InboxAnswer.self, timeout: .seconds(15))
        }
    }

    public func dismiss(_ item: InboxItem) async {
        let engine = engine
        await run(item) {
            _ = try await engine.call(
                "inbox.dismiss", InboxIdParams(id: item.id), as: InboxAnswer.self, timeout: .seconds(15))
        }
    }

    private func standing(_ key: String, _ work: () async throws -> Void) async {
        standingBusy = key
        do {
            try await work()
            standingError = nil
        } catch {
            standingError = wording.describe(error)
        }
        standingBusy = nil
        await refreshStanding()
    }

    public func confirm(_ schedule: ScheduleRow) async {
        let engine = engine
        await standing(schedule.id) {
            _ = try await engine.call(
                "schedule.confirm", ScheduleConfirmParams(id: schedule.id, digest: schedule.digest),
                as: InboxAnswer.self, timeout: .seconds(15))
        }
    }

    public func remove(_ schedule: ScheduleRow) async {
        let engine = engine
        await standing(schedule.id) {
            _ = try await engine.call(
                "schedule.remove", InboxIdParams(id: schedule.id), as: InboxAnswer.self, timeout: .seconds(15))
        }
    }

    public func approve(_ rule: RuleRow, logOnly: Bool) async {
        let engine = engine
        await standing(rule.id) {
            _ = try await engine.call(
                "rule.approve", RuleApproveParams(id: rule.id, revision: rule.revision, logOnly: logOnly),
                as: InboxAnswer.self, timeout: .seconds(15))
        }
    }

    private var trimmedAddress: String { typedAddress.trimmingCharacters(in: .whitespaces) }

    public var canAddOwnerAddress: Bool { standingBusy == nil && !trimmedAddress.isEmpty }

    public func addOwnerAddress() async {
        let address = trimmedAddress
        guard !address.isEmpty else { return }
        let engine = engine
        await standing("owner-add") {
            _ = try await engine.call(
                "assist.owner_add", OwnerAddressParams(address: address),
                as: InboxAnswer.self, timeout: .seconds(15))
        }
        if standingError == nil { typedAddress = "" }
    }

    public func removeOwnerAddress(_ address: String) async {
        let engine = engine
        await standing(address) {
            _ = try await engine.call(
                "assist.owner_remove", OwnerAddressParams(address: address),
                as: InboxAnswer.self, timeout: .seconds(15))
        }
    }
}
