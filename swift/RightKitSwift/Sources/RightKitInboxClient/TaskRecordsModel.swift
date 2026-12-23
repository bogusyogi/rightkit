import Foundation
import Observation
import RightKitEngineClient

/// What a task record's engine status means. The host words each one.
public enum TaskRecordOutcome: Sendable, Equatable {
    case done, failed, cancelled, waiting, working
}

public struct TaskEffect: Identifiable, Sendable, Equatable {
    public let id: String
    public let summary: String
    public let state: String
}

public struct TaskRecord: Identifiable, Sendable, Equatable {
    public let id: String
    public let asked: String?
    public let askedAt: Date?
    public let status: String
    public let runner: String?
    public let result: String?
    public let effects: [TaskEffect]

    public var outcome: TaskRecordOutcome {
        switch status {
        case "succeeded", "answered", "completed": return .done
        case "failed", "error": return .failed
        case "cancelled": return .cancelled
        case "waiting_for_user", "waiting_user", "waiting-user": return .waiting
        default: return .working
        }
    }

    public var failed: Bool { outcome == .failed }

    public var open: Bool { outcome == .working || outcome == .waiting }
}

@MainActor
@Observable
public final class TaskRecordsModel {
    private let engine: any EngineClient
    public private(set) var records: [TaskRecord] = []
    public private(set) var error: String?
    public private(set) var cancelError: String?
    public private(set) var loaded = false

    public init(engine: any EngineClient) {
        self.engine = engine
    }

    public func run() async {
        while !Task.isCancelled {
            await refresh()
            try? await Task.sleep(for: .seconds(5))
        }
    }

    public func cancel(_ taskId: String) async {
        cancelError = nil
        do {
            _ = try await EngineWire.call(engine, "task.cancel", ["taskId": taskId])
        } catch is CancellationError {
            return
        } catch {
            cancelError = EngineWire.describe(error)
        }
        await refresh()
    }

    public func refresh() async {
        do {
            let tasks = try await EngineWire.call(engine, "task.list", ["after": 0, "limit": 200])
            let thread = try await EngineWire.call(engine, "thread.read", ["after": 0, "limit": 200])
            var byMessage: [String: (String, Date?)] = [:]
            for row in thread["messages"] as? [[String: Any]] ?? [] {
                guard let id = EngineWire.text(row["message_id"]) else { continue }
                byMessage[id] = (
                    row["body"] as? String ?? "",
                    EngineWire.date(milliseconds: EngineWire.number(row["created_at_ms"]))
                )
            }
            var found: [TaskRecord] = []
            for row in tasks["tasks"] as? [[String: Any]] ?? [] {
                let links = row["links"] as? [String: Any]
                let task = row["task"] as? [String: Any]
                guard let id = EngineWire.text(links?["task_id"]) ?? EngineWire.text(task?["task_id"]) else { continue }
                let asked = EngineWire.text(links?["message_id"]).flatMap { byMessage[$0] }
                let result = (task?["result"] as? [String: Any]).flatMap { EngineWire.text($0["text"]) }
                    ?? EngineWire.text(task?["error"])
                    ?? (task?["error"] as? [String: Any]).flatMap { EngineWire.text($0["message"]) ?? EngineWire.text($0["code"]) }
                let effects = (task?["effects"] as? [[String: Any]] ?? []).enumerated().map { index, effect in
                    TaskEffect(
                        id: EngineWire.text(effect["effect_id"]) ?? "\(index)",
                        summary: EngineWire.text(effect["summary"]) ?? EngineWire.text(effect["kind"]) ?? "",
                        state: EngineWire.text(effect["state"]) ?? "")
                }
                found.append(
                    TaskRecord(
                        id: id,
                        asked: asked?.0,
                        askedAt: asked?.1,
                        status: EngineWire.text(task?["status"]) ?? EngineWire.text(task?["state"]) ?? "",
                        runner: EngineWire.text(links?["runner"]),
                        result: result,
                        effects: effects))
            }
            records = found.reversed()
            error = nil
        } catch is CancellationError {
            return
        } catch {
            records = []
            self.error = EngineWire.describe(error)
        }
        loaded = true
    }
}
