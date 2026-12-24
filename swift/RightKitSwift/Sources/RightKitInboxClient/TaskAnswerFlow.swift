#if os(macOS)
import Foundation
import RightKitEngineClient
import RightKitSystem

/// Shows how the owner's agent tasks end, one card at a time, and a card with a stop button while
/// one runs. Follows the engine's task events.
@MainActor
public final class TaskAnswerFlow {
    /// How a task ended.
    public enum Outcome: Equatable, Sendable {
        case stopped
        case succeeded(text: String)
        case notSignedIn
        case failed(message: String?)
    }

    public struct Answer: Equatable, Sendable {
        let taskID: String
        public let kind: String
        let status: String
        /// The result text of a task that succeeded.
        public let text: String?
        public let failureCode: String?
        public let failureMessage: String?

        /// The task is of the kind that also shows while it runs.
        public let isOfRunningKind: Bool

        public var isStopped: Bool { status == "cancelled" || failureCode == "cancelled" }

        public var outcome: Outcome {
            if isStopped { return .stopped }
            if let text { return .succeeded(text: text) }
            if failureCode == "agent_not_signed_in" { return .notSignedIn }
            return .failed(message: failureMessage)
        }
    }

    public enum Card: Equatable, Sendable {
        case answer(Answer, expanded: Bool)
        case running
        case stopping
    }

    public enum Choice: Sendable { case stop, toggle, copy, other }

    private static let topics = ["task.succeeded", "task.failed", "task.cancelled", "task.uncertain",
                                 "task.running", "task.waiting-user"]
    private static let answerTopics: Set<String> = ["task.succeeded", "task.failed", "task.cancelled"]
    private static let settleTries = 3

    private let engine: HostEngineLink
    private let kinds: Set<String>
    private let runningKind: String
    private let interval: TimeInterval
    private let blocked: @MainActor () -> Bool
    private let copy: @MainActor (String) -> Void
    private let present: @MainActor (Card?) -> Bool
    private let loop: RightKitPollLoop
    private let cards: RightKitCardQueue<Answer>
    private var subscription: Task<Void, Never>?
    private var expanded = false
    private var running: String?
    private var runningShown = false
    private var stopping = false

    /// `kinds` are the task kinds whose end is shown; a task of `runningKind` also shows while it runs.
    public init(
        engine: HostEngineLink, kinds: Set<String>, runningKind: String, interval: TimeInterval,
        shownFor: TimeInterval, afterHover: TimeInterval, blocked: @escaping @MainActor () -> Bool,
        copy: @escaping @MainActor (String) -> Void, present: @escaping @MainActor (Card?) -> Bool
    ) {
        self.engine = engine
        self.kinds = kinds
        self.runningKind = runningKind
        self.interval = interval
        self.blocked = blocked
        self.copy = copy
        self.present = present
        loop = RightKitPollLoop(every: interval, tolerance: interval / 4)
        cards = RightKitCardQueue(shownFor: shownFor, afterHover: afterHover)
        cards.blocked = blocked
        cards.present = { [weak self] answer in
            guard let self else { return false }
            guard let answer else {
                self.expanded = false
                return self.present(nil)
            }
            return self.present(.answer(answer, expanded: self.expanded))
        }
    }

    public func start() {
        loop.start { [weak self] in self?.tick() }
    }

    public func stop() {
        loop.stop()
        unsubscribe()
        running = nil
        runningShown = false
        stopping = false
    }

    public var holdsScreen: Bool { cards.shown != nil || runningShown }

    private func tick() {
        guard engine.isAvailable else {
            unsubscribe()
            engine.detach()
            return
        }
        if subscription == nil {
            subscription = Task { [weak self] in
                await self?.follow()
                if !Task.isCancelled { self?.subscription = nil }
            }
        }
        offer()
    }

    private func unsubscribe() {
        subscription?.cancel()
        subscription = nil
    }

    private func follow() async {
        guard let events = engine.subscribe(Self.topics) else { return }
        do {
            for try await event in events {
                await receive(event)
                offer()
            }
        } catch {
        }
    }

    private func receive(_ event: EngineEvent) async {
        guard let payload = (try? JSONSerialization.jsonObject(with: event.payload)) as? [String: Any],
              (payload["detail"] as? [String: Any])?["origin_kind"] as? String == "owner",
              let taskID = payload["task_id"] as? String else { return }
        switch event.topic {
        case "task.running", "task.waiting-user":
            await noteRunning(taskID)
        case "task.cancelled", "task.uncertain", "task.succeeded", "task.failed":
            endRunning(taskID)
        default:
            break
        }
        guard Self.answerTopics.contains(event.topic) else { return }
        for _ in 0..<Self.settleTries {
            do {
                try await settle(taskID)
                return
            } catch let error as EngineError where !error.retryable && error.code != "delivery_unknown" {
                return
            } catch {
                try? await Task.sleep(for: .seconds(interval))
            }
        }
    }

    private func settle(_ taskID: String) async throws {
        let status = try await engine.object("task.status", ["taskId": taskID])
        guard let kind = status["kind"] as? String, kinds.contains(kind) else { return }
        let result = try await engine.object("task.result", ["taskId": taskID])
        if result["status"] as? String == "succeeded" {
            let body = result["result"] as? [String: Any]
            cards.enqueue(Answer(taskID: taskID, kind: kind, status: "succeeded", text: body?["text"] as? String ?? "",
                                 failureCode: nil, failureMessage: nil, isOfRunningKind: kind == runningKind))
        } else {
            let error = result["error"] as? [String: Any]
            cards.enqueue(Answer(taskID: taskID, kind: kind, status: result["status"] as? String ?? "failed", text: nil,
                                 failureCode: error?["code"] as? String,
                                 failureMessage: error?["message"] as? String,
                                 isOfRunningKind: kind == runningKind))
        }
    }

    private func offer() {
        if running != nil, !runningShown, cards.shown == nil { showRunning() }
        guard !runningShown else { return }
        if cards.shown == nil { expanded = false }
        cards.offer()
    }

    private func noteRunning(_ taskID: String) async {
        guard running != taskID,
              await engine.reply("task.status", ["taskId": taskID])?["kind"] as? String == runningKind else { return }
        running = taskID
        stopping = false
    }

    private func endRunning(_ taskID: String) {
        guard running == taskID else { return }
        running = nil
        stopping = false
        guard runningShown else { return }
        runningShown = false
        if !blocked() { _ = present(nil) }
    }

    private func showRunning() {
        guard !blocked() else { return }
        if present(stopping ? .stopping : .running) { runningShown = true }
    }

    public func choose(_ choice: Choice) {
        guard let answer = cards.shown else {
            if runningShown, choice == .stop, !stopping {
                stopping = true
                showRunning()
                Task { [engine] in _ = await engine.value("agent.stop") }
            }
            return
        }
        switch choice {
        case .toggle:
            expanded.toggle()
            if !cards.show(answer) { expanded.toggle() }
        case .copy:
            if let text = answer.text, !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { copy(text) }
            cards.clear()
        case .stop, .other:
            cards.clear()
        }
    }

    public func hover(_ on: Bool) {
        if runningShown, cards.shown == nil { return }
        cards.hover(on)
    }
}
#endif
