import Foundation
import Observation
import RightKitEngineClient

public struct ThreadMessage: Identifiable, Sendable, Equatable {
    public let id: String
    public let order: Int64
    public let fromPerson: Bool
    public let body: String
    public let at: Date?
    public let taskID: String?
}

public struct ThreadTask: Identifiable, Sendable, Equatable {
    public let id: String
    public let state: String
    public let kind: String
    public let label: String
    public let at: Date?

    public var running: Bool {
        ["accepted", "queued", "running", "waiting", "working", "claimed"].contains(state)
    }
}

@MainActor
@Observable
public final class EngineThreadModel {
    private let engine: any EngineClient
    private let askMethod: String
    public private(set) var messages: [ThreadMessage] = []
    public private(set) var tasks: [ThreadTask] = []
    public private(set) var error: String?
    public private(set) var sending = false
    public private(set) var loaded = false
    public var draft = ""

    /// `askMethod` is the engine command that posts a person's request to the thread.
    public init(engine: any EngineClient, askMethod: String) {
        self.engine = engine
        self.askMethod = askMethod
    }

    public var canSend: Bool { !sending && !draft.isEmpty }

    /// Whether the thread was read and holds no message yet.
    public var isEmptyThread: Bool { loaded && messages.isEmpty && error == nil }

    public func run() async {
        while !Task.isCancelled {
            await refresh()
            try? await Task.sleep(for: .seconds(3))
        }
    }

    public func refresh() async {
        await readThread()
        await readTasks()
        loaded = true
    }

    private func readThread() async {
        var collected: [ThreadMessage] = []
        var after: Int64 = 0
        do {
            for _ in 0..<20 {
                let page = try await EngineWire.call(engine, "thread.read", ["after": after, "limit": 200])
                let rows = page["messages"] as? [[String: Any]] ?? []
                for row in rows {
                    guard let id = EngineWire.text(row["message_id"]) else { continue }
                    let order = EngineWire.number(row["order"]) ?? 0
                    let author = row["author"] as? [String: Any]
                    collected.append(
                        ThreadMessage(
                            id: id,
                            order: order,
                            fromPerson: (author?["kind"] as? String) == "person",
                            body: row["body"] as? String ?? "",
                            at: EngineWire.date(milliseconds: EngineWire.number(row["created_at_ms"])),
                            taskID: EngineWire.text(row["task_id"])
                        ))
                    after = max(after, order)
                }
                if rows.count < 200 { break }
            }
            messages = Array(collected.suffix(80))
            error = nil
        } catch is CancellationError {
            return
        } catch {
            self.error = EngineWire.describe(error)
        }
    }

    private func readTasks() async {
        do {
            let page = try await EngineWire.call(engine, "task.list", ["after": 0, "limit": 200])
            let rows = page["tasks"] as? [[String: Any]] ?? []
            var found: [ThreadTask] = []
            for row in rows {
                let links = row["links"] as? [String: Any]
                let task = row["task"] as? [String: Any]
                guard let id = EngineWire.text(task?["task_id"]) ?? EngineWire.text(links?["task_id"]) else { continue }
                let state = EngineWire.text(task?["state"]) ?? EngineWire.text(task?["status"]) ?? "accepted"
                let kind = EngineWire.text(task?["kind"]) ?? "task"
                let label = EngineWire.text(task?["label"]) ?? EngineWire.text(task?["summary"]) ?? Self.words(kind)
                let at = EngineWire.number(task?["updated_at_ms"]) ?? EngineWire.number(task?["created_at_ms"])
                found.append(ThreadTask(id: id, state: state, kind: kind, label: label, at: EngineWire.date(milliseconds: at)))
            }
            tasks = found.reversed()
        } catch is CancellationError {
            return
        } catch {
            if self.error == nil { self.error = EngineWire.describe(error) }
        }
    }

    public func send() async {
        let text = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty, !sending else { return }
        sending = true
        defer { sending = false }
        do {
            _ = try await EngineWire.call(
                engine,
                askMethod,
                ["prompt": text, "requestId": UUID().uuidString.lowercased()],
                timeout: .seconds(30)
            )
            draft = ""
            error = nil
            await refresh()
        } catch is CancellationError {
            return
        } catch {
            self.error = EngineWire.describe(error)
        }
    }

    private static func words(_ kind: String) -> String {
        kind.replacingOccurrences(of: "_", with: " ").replacingOccurrences(of: ".", with: " ")
    }
}
