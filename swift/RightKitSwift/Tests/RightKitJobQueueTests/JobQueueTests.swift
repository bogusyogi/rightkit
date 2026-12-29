import Foundation
import Testing
@testable import RightKitJobQueue

@Suite struct JobQueueTests {
    private func makeTempDir() throws -> URL {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rk-jobqueue-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }

    @Test func failedSaveDoesNotLeaveJobInMemoryOrLeakIntoLaterSave() async throws {
        let dir = try makeTempDir()
        defer { try? FileManager.default.removeItem(at: dir) }
        let blockedParent = dir.appendingPathComponent("queue-dir")
        let queueURL = blockedParent.appendingPathComponent("jobs.json")
        let queue = try JobQueue<String>(fileURL: queueURL)

        // Block creating the parent directory by placing a regular file where the directory belongs.
        try Data("blocker".utf8).write(to: blockedParent)
        await #expect(throws: (any Error).self) {
            _ = try await queue.enqueue("refused-first")
        }
        #expect(await queue.all.isEmpty)

        // Unblock and enqueue a second message: neither the active queue nor a reopened queue may contain the first.
        try FileManager.default.removeItem(at: blockedParent)
        let secondID = try await queue.enqueue("accepted-second")
        let active = await queue.all
        #expect(active.map(\.id) == [secondID])
        #expect(active.map(\.payload) == ["accepted-second"])

        let reopened = try JobQueue<String>(fileURL: queueURL)
        let persisted = await reopened.all
        #expect(persisted.map(\.id) == [secondID])
        #expect(persisted.map(\.payload) == ["accepted-second"])
    }

    @Test func supersededWorkerCannotCompleteOrFailReclaimedLease() async throws {
        let dir = try makeTempDir()
        defer { try? FileManager.default.removeItem(at: dir) }
        let queueURL = dir.appendingPathComponent("jobs.json")
        let queue = try JobQueue<String>(fileURL: queueURL, maxAttempts: 5)
        let t0 = Date(timeIntervalSince1970: 1_000)

        let id = try await queue.enqueue("work", now: t0)
        let claimA = try #require(try await queue.claim(now: t0, leaseSeconds: 10))
        let tokenA = try #require(claimA.claimToken)
        #expect(claimA.id == id)
        #expect(claimA.attempts == 1)

        // Lease expires; worker B reclaims the same job with a distinct token.
        let t1 = t0.addingTimeInterval(15)
        let claimB = try #require(try await queue.claim(now: t1, leaseSeconds: 10))
        let tokenB = try #require(claimB.claimToken)
        #expect(claimB.id == id)
        #expect(claimB.attempts == 2)
        #expect(tokenA != tokenB)

        // Worker A arrives late and tries both complete and fail: both are rejected as superseded.
        await #expect(throws: JobQueueError.leaseSuperseded(id)) {
            try await queue.complete(id, token: tokenA)
        }
        await #expect(throws: JobQueueError.leaseSuperseded(id)) {
            try await queue.fail(id, token: tokenA, reason: "late failure", retry: true)
        }
        #expect(await queue.all.first?.claimToken == tokenB)

        // Worker B settles its own lease cleanly.
        try await queue.complete(id, token: tokenB)
        #expect(await queue.all.first?.state == .done)
    }

    @Test func decodesLegacyClaimedStateWithoutToken() async throws {
        let dir = try makeTempDir()
        defer { try? FileManager.default.removeItem(at: dir) }
        let queueURL = dir.appendingPathComponent("legacy.json")
        // Legacy format encoded `.claimed(leaseUntil:)` without a `token` key.
        let legacyJSON = """
        [
          {
            "id": "job-1",
            "payload": "hello",
            "enqueuedAt": 1000,
            "attempts": 1,
            "state": {
              "claimed": {
                "leaseUntil": 1010
              }
            }
          }
        ]
        """
        try Data(legacyJSON.utf8).write(to: queueURL)

        let queue = try JobQueue<String>(fileURL: queueURL)
        let loaded = await queue.all
        #expect(loaded.count == 1)
        #expect(loaded[0].claimLeaseUntil == Date(timeIntervalSinceReferenceDate: 1010))
        #expect(loaded[0].claimToken != nil)
    }
}
