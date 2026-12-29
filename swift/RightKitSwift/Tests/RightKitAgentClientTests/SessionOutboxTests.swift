#if !os(watchOS)
import Foundation
import RightKitJobQueue
import RightKitStore
import XCTest
@testable import RightKitAgentClient

private final class RecordingDaemonClient: DaemonClienting, @unchecked Sendable {
    private let lock = NSLock()
    private(set) var sentMessages: [(session: String, text: String, nonce: String)] = []
    var onSend: (@Sendable (String, String) async throws -> MessageDeliveryReceipt?)?

    func health() async -> Bool { true }
    func listSessions() async throws -> [SessionSummary] { [] }
    func orchestrationSettings() async throws -> OrchestrationSettings { throw DaemonError.transport("unused") }
    func eventHistory(session id: String) async throws -> [ProtocolEvent] { [] }
    func events(session id: String, after seq: Int) -> AsyncThrowingStream<ProtocolEvent, Error> {
        AsyncThrowingStream { $0.finish() }
    }

    func sendMessage(
        session id: String, text: String, nonce: String, workspaceRoot: String?
    ) async throws -> MessageDeliveryReceipt? {
        let handler = lock.withLock { () -> (@Sendable (String, String) async throws -> MessageDeliveryReceipt?)? in
            sentMessages.append((id, text, nonce))
            return onSend
        }
        if let handler {
            return try await handler(text, nonce)
        }
        return MessageDeliveryReceipt(state: .delivered, msgId: "msg-\(nonce)")
    }

    func resolveToolApproval(
        session id: String, toolCallId: String, approved: Bool, execpolicyAmendment: [String]?
    ) async throws {}
    func installSkill(slug: String, content: String, name: String?, description: String?, tags: [String]) async throws {}
    func answerQuestion(session id: String, questionId: String, answers: [String]) async throws {}
    func resolvePlan(session id: String, planId: String, approved: Bool) async throws {}
    func interrupt(session id: String) async throws {}
    func steer(session id: String, text: String) async throws {}
    func setModel(session id: String, model: String) async throws {}
    func createSession(title: String, workspaceRoot: String) async throws -> String { "s" }
    func deleteSession(id: String) async throws {}
}

private final class ManualClock: @unchecked Sendable {
    private let lock = NSLock()
    private var current: Date
    private var waiters: [(id: UUID, deadline: Date, continuation: CheckedContinuation<Void, Error>)] = []
    private(set) var scheduledDelays: [TimeInterval] = []

    init(start: Date) {
        current = start
    }

    var now: Date {
        lock.withLock { current }
    }

    var activeWaiterCount: Int {
        lock.withLock { waiters.count }
    }

    func sleep(seconds: TimeInterval) async throws {
        let id = UUID()
        let shouldWait: Bool = lock.withLock {
            scheduledDelays.append(seconds)
            return seconds > 0
        }
        guard shouldWait else { return }
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
                lock.withLock {
                    if Task.isCancelled {
                        continuation.resume(throwing: CancellationError())
                        return
                    }
                    let deadline = current.addingTimeInterval(seconds)
                    if deadline <= current {
                        continuation.resume()
                    } else {
                        waiters.append((id, deadline, continuation))
                    }
                }
            }
        } onCancel: {
            self.cancelWaiter(id: id)
        }
    }

    func advance(by seconds: TimeInterval) {
        let ready: [CheckedContinuation<Void, Error>] = lock.withLock {
            current = current.addingTimeInterval(seconds)
            var due: [CheckedContinuation<Void, Error>] = []
            waiters.removeAll { waiter in
                if waiter.deadline <= current {
                    due.append(waiter.continuation)
                    return true
                }
                return false
            }
            return due
        }
        for continuation in ready {
            continuation.resume()
        }
    }

    private func cancelWaiter(id: UUID) {
        let removed: CheckedContinuation<Void, Error>? = lock.withLock {
            guard let index = waiters.firstIndex(where: { $0.id == id }) else { return nil }
            return waiters.remove(at: index).continuation
        }
        removed?.resume(throwing: CancellationError())
    }
}

@MainActor
final class SessionOutboxTests: XCTestCase {
    private var tempDir: URL!

    override func setUpWithError() throws {
        tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rk-session-outbox-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: tempDir)
    }

    private func makeModel(
        queue: JobQueue<OutboxMessage>,
        client: RecordingDaemonClient,
        clock: ManualClock
    ) -> SessionViewModel {
        let model = SessionViewModel(
            sessionId: "sess-\(UUID().uuidString)",
            daemonID: "daemon-\(UUID().uuidString)",
            client: client,
            didBecomeActive: Notification.Name("test.active.\(UUID().uuidString)"),
            didEnterBackground: Notification.Name("test.bg.\(UUID().uuidString)"),
            outboxQueue: queue
        )
        model.outboxNow = { clock.now }
        model.outboxSleep = { seconds in try await clock.sleep(seconds: seconds) }
        return model
    }

    /// The queue writes real files, so a count of yields is no bound: wait for the state itself.
    @MainActor
    private func waitUntil(_ reached: @MainActor () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(10)
        while !reached(), ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(2))
        }
    }

    func testReopenedClaimedJobWakesAtLeaseExpiryAndDeliversWithoutNewConnectivityEvent() async throws {
        let queueURL = tempDir.appendingPathComponent("outbox.json")
        let t0 = Date(timeIntervalSince1970: 10_000)

        // Prior process enqueued and claimed a message, then died before completing it.
        let previousQueue = try JobQueue<OutboxMessage>(fileURL: queueURL, maxAttempts: Int.max)
        _ = try await previousQueue.enqueue(OutboxMessage(nonce: "n1", text: "from previous run"), now: t0)
        _ = try await previousQueue.claim(now: t0, leaseSeconds: MessageOutbox.claimLeaseSeconds)

        // Reopen 2 seconds later while the 10s lease is still live.
        let reopenedQueue = try JobQueue<OutboxMessage>(fileURL: queueURL, maxAttempts: Int.max)
        let client = RecordingDaemonClient()
        let clock = ManualClock(start: t0.addingTimeInterval(2))
        let model = makeModel(queue: reopenedQueue, client: client, clock: clock)

        model.setConnectionState(.online)
        await model.drainOutbox()

        // Claim is still unexpired so nothing was sent yet, and one wake task is waiting for the remaining 8s.
        XCTAssertTrue(client.sentMessages.isEmpty)
        XCTAssertEqual(model.outbox.count, 1)
        XCTAssertEqual(model.outbox.first?.inFlight, true)
        try await waitUntil { clock.activeWaiterCount > 0 }
        XCTAssertEqual(clock.activeWaiterCount, 1)

        // Advance the test clock past lease expiry (no new connectivity event).
        clock.advance(by: 8.5)
        try await waitUntil { !client.sentMessages.isEmpty && model.outbox.isEmpty }

        XCTAssertEqual(client.sentMessages.map(\.text), ["from previous run"])
        XCTAssertTrue(model.outbox.isEmpty)
        let remaining = await reopenedQueue.all
        XCTAssertTrue(remaining.isEmpty)
    }

    func testOnlineEnqueueTriggersDrainAndStopCancelsScheduledWake() async throws {
        let queueURL = tempDir.appendingPathComponent("outbox-online.json")
        let t0 = Date(timeIntervalSince1970: 20_000)
        let queue = try JobQueue<OutboxMessage>(fileURL: queueURL, maxAttempts: Int.max)
        let client = RecordingDaemonClient()
        let clock = ManualClock(start: t0)
        let model = makeModel(queue: queue, client: client, clock: clock)

        model.setConnectionState(.online)
        await model.enqueueOutbox(OutboxMessage(nonce: "n2", text: "queued while online"))
        try await waitUntil { !client.sentMessages.isEmpty && model.outbox.isEmpty }
        XCTAssertEqual(client.sentMessages.map(\.text), ["queued while online"])
        XCTAssertTrue(model.outbox.isEmpty)

        // Verify stop cancels a scheduled wake task so advancing the clock does not deliver.
        _ = try await queue.enqueue(OutboxMessage(nonce: "n3", text: "held"), now: clock.now)
        _ = try await queue.claim(now: clock.now, leaseSeconds: MessageOutbox.claimLeaseSeconds)
        await model.drainOutbox()
        try await waitUntil { clock.activeWaiterCount > 0 }
        XCTAssertEqual(clock.activeWaiterCount, 1)

        model.stop()
        try await waitUntil { clock.activeWaiterCount == 0 }
        XCTAssertEqual(clock.activeWaiterCount, 0)
        clock.advance(by: 20)
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(client.sentMessages.map(\.text), ["queued while online"])
    }

    func testSettlementPersistenceFailureIsReportedInsteadOfSwallowed() async throws {
        let subDir = tempDir.appendingPathComponent("sub", isDirectory: true)
        let queueURL = subDir.appendingPathComponent("outbox.json")
        let t0 = Date(timeIntervalSince1970: 30_000)
        let queue = try JobQueue<OutboxMessage>(fileURL: queueURL, maxAttempts: Int.max)
        _ = try await queue.enqueue(OutboxMessage(nonce: "n-settle", text: "deliver me"), now: t0)

        let client = RecordingDaemonClient()
        // While delivering, replace the queue file with a directory so `complete` cannot persist.
        client.onSend = { _, nonce in
            try? FileManager.default.removeItem(at: queueURL)
            try? FileManager.default.createDirectory(at: queueURL, withIntermediateDirectories: false)
            return MessageDeliveryReceipt(state: .delivered, msgId: "m-\(nonce)")
        }
        let clock = ManualClock(start: t0)
        let model = makeModel(queue: queue, client: client, clock: clock)
        model.setConnectionState(.online)
        await model.drainOutbox()

        XCTAssertEqual(client.sentMessages.map(\.text), ["deliver me"])
        XCTAssertTrue(
            model.msgs.contains { $0.role == .error && $0.text.contains(model.labels.outboxNotSaved) },
            "expected settlement save failure to be surfaced in transcript"
        )
    }
}
#endif
