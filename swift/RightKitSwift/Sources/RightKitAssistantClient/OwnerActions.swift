import Foundation
import Observation

/// What the owner does to inbox items, one at a time, and what came of it.
@MainActor @Observable
public final class InboxActions {
    public private(set) var busyID: String?
    public private(set) var notice: String?
    public private(set) var started: String?

    private let startedWords: String

    public init(startedWords: String) {
        self.startedWords = startedWords
    }

    public func snooze(_ item: AgentInboxItem, seconds: Int, in assistant: AssistantModel) {
        Task {
            busyID = item.id
            notice = await assistant.snooze(item, forSeconds: seconds)
            busyID = nil
        }
    }

    public func act(_ item: AgentInboxItem, _ action: AgentInboxItem.Action, in assistant: AssistantModel) {
        Task {
            busyID = item.id
            notice = nil
            started = nil
            switch await assistant.act(item, action: action) {
            case .started: started = startedWords
            case .failed(let why): notice = why
            }
            busyID = nil
        }
    }

    public func dismiss(_ item: AgentInboxItem, in assistant: AssistantModel) {
        Task {
            busyID = item.id
            notice = await assistant.dismiss(item)
            busyID = nil
        }
    }
}

/// One owner answer at a time to what waits for approval.
@MainActor @Observable
public final class OwnerActionRunner {
    public private(set) var busyID: String?
    public private(set) var notice: String?
    public private(set) var done: String?

    public init() {}

    public func run(_ id: String, _ work: @escaping @MainActor () async -> AssistantModel.OwnerResult) {
        Task {
            busyID = id
            notice = nil
            done = nil
            switch await work() {
            case .done(let words): done = words
            case .failed(let why): notice = why
            }
            busyID = nil
        }
    }
}

extension AgentInboxItem {
    /// Seconds from now to the next 8 o'clock that is at least an hour away.
    public static var secondsToNextMorning: Int {
        let next = Calendar.current.nextDate(after: .now.addingTimeInterval(3600), matching: DateComponents(hour: 8),
                                             matchingPolicy: .nextTime)
        return max(60, Int(next?.timeIntervalSinceNow ?? 24 * 3600))
    }
}

/// How long the phone lets a finding sleep. The host words each choice.
public enum AgentSnoozeChoice: CaseIterable, Identifiable, Sendable {
    case hour
    case fourHours
    case nextMorning

    public var id: Self { self }

    public var seconds: Int {
        switch self {
        case .hour: return 3600
        case .fourHours: return 4 * 3600
        case .nextMorning: return AgentInboxItem.secondsToNextMorning
        }
    }
}

extension AssistantModel {
    /// Reads the inbox, targets and profile every 30 seconds until cancelled.
    public func watchInbox() async {
        var first = true
        while !Task.isCancelled {
            await refreshInbox(force: first)
            await refreshTargets()
            await refreshProfile()
            first = false
            do { try await Task.sleep(for: .seconds(30)) } catch { return }
        }
    }

    /// Reads what waits for approval every 5 seconds until cancelled.
    public func watchApprovals() async {
        while !Task.isCancelled {
            await refreshApprovals()
            do { try await Task.sleep(for: .seconds(5)) } catch { return }
        }
    }
}
