#if os(macOS)
import Foundation
import RightKitEngineClient
import RightKitSystem

/// Where a spoken request stands, as the engine's voice card names it.
public enum AssistantVoicePhase: String, Sendable {
    case idle, listening, hearing, heard, working, cancelling, done, ran, typed, failed, unknown
    case waitingOnYou = "waiting_on_you"
    case waitingDevice = "waiting_device"

    var isOutcome: Bool {
        switch self {
        case .heard, .done, .ran, .typed, .failed: return true
        default: return false
        }
    }
}

/// The one thing the assistant is doing now. The host words each case.
public enum AssistantActivityState: Equatable, Sendable {
    case needsYou(Int)
    case listening, heard, cancelling, working, waitingDevice, failed, done, unknown, resting

    private static let workingStates: Set<String> = ["accepted", "queued", "leased", "running"]

    /// `needs` and `tasks` are nil when they could not be read.
    init(needs: Int?, phase: AssistantVoicePhase?, tasks: [String]?) {
        let states = tasks ?? []
        let waiting = max(needs ?? 0, states.filter { $0 == "waiting-user" }.count, phase == .waitingOnYou ? 1 : 0)
        if waiting > 0 {
            self = .needsYou(waiting)
        } else if phase == .listening || phase == .hearing {
            self = .listening
        } else if phase == .heard {
            self = .heard
        } else if phase == .cancelling || states.contains("cancel-requested") {
            self = .cancelling
        } else if phase == .working || states.contains(where: Self.workingStates.contains) {
            self = .working
        } else if phase == .waitingDevice || states.contains("waiting-device") {
            self = .waitingDevice
        } else if phase == .failed {
            self = .failed
        } else if phase == .done || phase == .ran || phase == .typed {
            self = .done
        } else if needs == nil || tasks == nil || phase == .unknown {
            self = .unknown
        } else {
            self = .resting
        }
    }
}

public struct AssistantActivity: Sendable {
    public struct RecentTask: Sendable {
        public let title: String?
        public let state: String
    }

    public let state: AssistantActivityState
    /// The voice card's notice, or else its words; empty when it has neither.
    public let voiceLine: String
    public let tasks: [RecentTask]
    /// What each open request is for, empty where it does not say.
    public let needs: [String]
}

/// Reads what the assistant is doing from the engine: open requests, the voice card and the last tasks.
public actor AssistantActivityReader {
    public struct Message: Sendable {
        /// Its place among the messages read, counting those left out for having no body.
        public let index: Int
        public let fromOwner: Bool
        public let body: String
    }

    private let engine: HostEngineLink
    private let outcomeSeconds: TimeInterval
    private let taskPage: Int
    private let shownTasks: Int
    private var voiceMark: String?
    private var voiceChanged = Date.distantPast
    private var taskCursor: UInt64 = 0
    private var recentTasks: [(id: String, title: String?)] = []

    /// A finished voice phase counts for `outcomeSeconds` after it was first seen.
    public init(engine: HostEngineLink, outcomeSeconds: TimeInterval, taskPage: Int, shownTasks: Int) {
        self.engine = engine
        self.outcomeSeconds = outcomeSeconds
        self.taskPage = taskPage
        self.shownTasks = shownTasks
    }

    public func read() async -> AssistantActivity {
        let needs = await needsPurposes()
        let voice = await call("voice.card")
        let tasks = await latestTasks()
        let raw = voice?["phase"] as? String ?? ""
        var phase = AssistantVoicePhase(rawValue: raw)
        let notice = voice?["notice"] as? String ?? ""
        var line = notice.isEmpty ? voice?["words"] as? String ?? "" : notice
        if let voice {
            let mark = "\(EngineWire.number(voice["seq"]) ?? 0)|\(raw)"
            if mark != voiceMark {
                voiceChanged = voiceMark == nil ? .distantPast : Date()
                voiceMark = mark
            }
            if phase?.isOutcome == true, Date().timeIntervalSince(voiceChanged) >= outcomeSeconds {
                phase = nil
                line = ""
            }
        }
        return AssistantActivity(
            state: AssistantActivityState(needs: needs?.count, phase: phase, tasks: tasks?.map(\.state)),
            voiceLine: line, tasks: tasks ?? [], needs: needs ?? [])
    }

    private func needsPurposes() async -> [String]? {
        guard await engine.isAvailable else { return nil }
        do {
            let reply = try await engine.object("needs.list")
            return (reply["requests"] as? [[String: Any]])?.map { $0["purpose"] as? String ?? "" }
        } catch let error as EngineError where error.code == "agent_off" {
            return []
        } catch {
            return nil
        }
    }

    private func latestTasks() async -> [AssistantActivity.RecentTask]? {
        var more = true
        while more {
            guard let reply = await call("task.list", ["after": taskCursor, "limit": taskPage]),
                  let rows = reply["tasks"] as? [[String: Any]] else { return nil }
            for row in rows {
                guard let id = row["id"] as? String else { continue }
                recentTasks.removeAll { $0.id == id }
                recentTasks.append((id: id, title: row["title"] as? String))
            }
            recentTasks = Array(recentTasks.suffix(shownTasks))
            let next = (reply["next"] as? NSNumber)?.uint64Value ?? taskCursor
            more = next > taskCursor
            taskCursor = next
        }
        var tasks: [AssistantActivity.RecentTask] = []
        for recent in recentTasks {
            guard let status = await call("task.status", ["taskId": recent.id]) else { continue }
            tasks.append(AssistantActivity.RecentTask(
                title: recent.title, state: status["state"] as? String ?? status["status"] as? String ?? ""))
        }
        return tasks
    }

    /// The last two messages of the thread.
    public func lastExchange() async -> [Message] {
        guard let head = await call("thread.read", ["limit": 1]),
              let last = EngineWire.number(head["last_order"]), last > 0,
              let reply = await call("thread.read", ["after": max(last - 2, 0), "limit": 2]),
              let messages = reply["messages"] as? [[String: Any]] else { return [] }
        return messages.enumerated().compactMap { index, message in
            guard let body = message["body"] as? String else { return nil }
            let author = message["author"]
            let kind = (author as? [String: Any])?["kind"] as? String ?? author as? String ?? ""
            return Message(index: index, fromOwner: ["person", "user", "owner"].contains(kind), body: body)
        }
    }

    /// How many of the owner's devices are online, or nil when none is known.
    public func devices() async -> (online: Int, total: Int)? {
        guard let devices = await call("circle.devices")?["devices"] as? [[String: Any]], !devices.isEmpty else { return nil }
        return (devices.filter { $0["online"] as? Bool == true }.count, devices.count)
    }

    private nonisolated func call(_ method: String, _ params: [String: Any] = [:]) async -> [String: Any]? {
        guard await engine.isAvailable else { return nil }
        return await engine.reply(method, params)
    }
}

/// Shows the engine's voice card while it says something new, and backs off after a failed read.
@MainActor
public final class VoiceCardWatch {
    public struct Card: Sendable {
        /// Nil for a phase this version does not know.
        public let phase: AssistantVoicePhase?
        public let words: String
        public let notice: String
    }

    public typealias Line = (title: String, detail: String)

    private let engine: HostEngineLink
    private let retryAfter: TimeInterval
    private let enabled: @MainActor () -> Bool
    private let line: @MainActor (Card) -> Line
    private let show: @MainActor (Line) -> Bool
    private let withdraw: @MainActor () -> Void
    private let loop: RightKitPollLoop
    private var retryAt = Date.distantPast
    private var lastLine = ""
    private var onCard = false

    public init(
        engine: HostEngineLink, interval: TimeInterval, tolerance: TimeInterval, retryAfter: TimeInterval,
        enabled: @escaping @MainActor () -> Bool, line: @escaping @MainActor (Card) -> Line,
        show: @escaping @MainActor (Line) -> Bool, withdraw: @escaping @MainActor () -> Void
    ) {
        self.engine = engine
        self.retryAfter = retryAfter
        self.enabled = enabled
        self.line = line
        self.show = show
        self.withdraw = withdraw
        loop = RightKitPollLoop(every: interval, tolerance: tolerance)
    }

    public func start() {
        loop.start { [weak self] in self?.probe() }
    }

    public func stop() {
        loop.stop()
        retire()
    }

    private func retire() {
        guard onCard else { return }
        onCard = false
        lastLine = ""
        withdraw()
    }

    private func probe() {
        guard enabled(), engine.isAvailable, Date() >= retryAt else {
            if !enabled() { retire() }
            return
        }
        loop.run { [weak self] in await self?.read() }
    }

    private func read() async {
        guard let card = await engine.reply("voice.card"), let phase = card["phase"] as? String else {
            retryAt = Date().addingTimeInterval(retryAfter)
            retire()
            return
        }
        let notice = card["notice"] as? String ?? ""
        if phase == AssistantVoicePhase.idle.rawValue && notice.isEmpty {
            retire()
            return
        }
        let next = line(Card(phase: AssistantVoicePhase(rawValue: phase), words: card["words"] as? String ?? "", notice: notice))
        let signature = "\(EngineWire.number(card["seq"]) ?? 0)|\(phase)|\(next.title)|\(next.detail)"
        guard signature != lastLine else { return }
        if show(next) {
            lastLine = signature
            onCard = true
        }
    }
}
#endif
