#if !os(watchOS)
import Foundation
import Observation

public struct RoutineMessages: Sendable {
    public var refused: String
    public var notPaired: String
    public var cancelled: String
    public var emptyPrompt: String
    public var scheduleFieldCount: String
    public var emptyTimeZone: String

    public init(
        refused: String,
        notPaired: String,
        cancelled: String,
        emptyPrompt: String,
        scheduleFieldCount: String,
        emptyTimeZone: String
    ) {
        self.refused = refused
        self.notPaired = notPaired
        self.cancelled = cancelled
        self.emptyPrompt = emptyPrompt
        self.scheduleFieldCount = scheduleFieldCount
        self.emptyTimeZone = emptyTimeZone
    }

    public func text(for error: Error) -> String {
        if let daemonError = error as? DaemonError {
            switch daemonError {
            case .http(_, let body):
                let trimmed = body.trimmingCharacters(in: .whitespacesAndNewlines)
                return trimmed.isEmpty ? refused : trimmed
            case .transport(let message), .decoding(let message):
                return message
            case .notConfigured:
                return notPaired
            case .cancelled:
                return cancelled
            }
        }
        return error.localizedDescription
    }
}

extension Routine {
    public var promptFirstLine: String {
        prompt.split(whereSeparator: \.isNewline).first.map(String.init) ?? prompt
    }
}

@MainActor
@Observable
public final class RoutineListModel {
    public private(set) var routines: [Routine] = []
    public private(set) var isLoading = false
    public private(set) var didLoad = false
    public private(set) var errorText: String?

    public let client: DaemonRoutinesClient
    @ObservationIgnored private let messages: RoutineMessages

    public init(client: DaemonRoutinesClient, messages: RoutineMessages) {
        self.client = client
        self.messages = messages
    }

    public func reload() async {
        isLoading = true
        defer { isLoading = false }
        do {
            routines = try await client.list()
            errorText = nil
        } catch {
            errorText = messages.text(for: error)
        }
        didLoad = true
    }

    public func setPaused(_ routine: Routine, paused: Bool) async {
        do {
            try await client.setPaused(id: routine.id, paused: paused)
            errorText = nil
        } catch {
            errorText = messages.text(for: error)
        }
        await reload()
    }

    public func runNow(_ routine: Routine) async {
        do {
            _ = try await client.runNow(id: routine.id)
            errorText = nil
        } catch {
            errorText = messages.text(for: error)
        }
        await reload()
    }

    public func delete(_ routine: Routine) async {
        do {
            try await client.delete(id: routine.id)
            errorText = nil
            routines.removeAll { $0.id == routine.id }
        } catch {
            errorText = messages.text(for: error)
        }
    }
}

@MainActor
@Observable
public final class RoutineRunsModel {
    public private(set) var runs: [RoutineRun] = []
    public private(set) var isLoading = false
    public private(set) var didLoad = false
    public private(set) var errorText: String?

    @ObservationIgnored private let client: DaemonRoutinesClient
    @ObservationIgnored private let routineID: String
    @ObservationIgnored private let messages: RoutineMessages

    public init(client: DaemonRoutinesClient, routineID: String, messages: RoutineMessages) {
        self.client = client
        self.routineID = routineID
        self.messages = messages
    }

    public func reload() async {
        isLoading = true
        defer { isLoading = false }
        do {
            runs = try await client.runs(id: routineID).sorted { $0.epochMinute > $1.epochMinute }
            errorText = nil
        } catch {
            errorText = messages.text(for: error)
        }
        didLoad = true
    }
}

@MainActor
@Observable
public final class RoutineDraftModel {
    public var prompt = ""
    public var cron: String
    public var timeZone: String
    public private(set) var isCreating = false
    public private(set) var errorText: String?

    @ObservationIgnored private let client: DaemonRoutinesClient
    @ObservationIgnored private let messages: RoutineMessages

    public init(
        client: DaemonRoutinesClient,
        messages: RoutineMessages,
        cron: String,
        timeZone: String = TimeZone.current.identifier
    ) {
        self.client = client
        self.messages = messages
        self.cron = cron
        self.timeZone = timeZone
    }

    public func create() async -> Bool {
        let trimmedPrompt = prompt.trimmingCharacters(in: .whitespacesAndNewlines)
        let fields = cron.split(whereSeparator: \.isWhitespace)
        let zone = timeZone.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedPrompt.isEmpty else {
            errorText = messages.emptyPrompt
            return false
        }
        guard fields.count == 5 else {
            errorText = messages.scheduleFieldCount
            return false
        }
        guard !zone.isEmpty else {
            errorText = messages.emptyTimeZone
            return false
        }
        isCreating = true
        defer { isCreating = false }
        do {
            _ = try await client.create(
                cronExpr: fields.joined(separator: " "), prompt: trimmedPrompt, timeZone: zone)
            errorText = nil
            return true
        } catch {
            errorText = messages.text(for: error)
            return false
        }
    }
}

extension Routine {
    /// The first line of the prompt, or `emptyPrompt` when it has none.
    public func title(emptyPrompt: String) -> String {
        let first = promptFirstLine
        return first.isEmpty ? emptyPrompt : first
    }

    /// Schedule and time zone, then the host's words for a paused routine and for its last run.
    public func scheduleLine(pausedSuffix: String, lastRunSuffix: (_ status: String) -> String) -> String {
        var text = "\(cronExpr) \(timeZone)"
        if paused { text += pausedSuffix }
        if let run = latestRun { text += lastRunSuffix(run.status) }
        return text
    }
}

extension RoutineListModel {
    public var showsFirstLoad: Bool { isLoading && !didLoad }
    public var showsEmptyState: Bool { didLoad && routines.isEmpty && errorText == nil }
}

extension RoutineRunsModel {
    public var showsFirstLoad: Bool { isLoading && !didLoad }
    public var showsEmptyState: Bool { didLoad && runs.isEmpty && errorText == nil }
}
#endif
