import Foundation

/// One job as stored and returned by ``JobQueue``.
public struct JobRecord<Payload: Codable & Sendable>: Codable, Sendable {
    public enum State: Codable, Equatable, Sendable {
        case queued
        /// Claimed by a worker until `leaseUntil` under `token`. An expired lease is claimable again with a new token.
        case claimed(leaseUntil: Date, token: UUID)
        case done
        /// Failed for good, with the last reason recorded.
        case failed(reason: String)

        private enum CodingKeys: String, CodingKey {
            case queued, claimed, done, failed
        }

        private enum EmptyCodingKeys: CodingKey {}

        private enum ClaimedCodingKeys: String, CodingKey {
            case leaseUntil, token
        }

        private enum FailedCodingKeys: String, CodingKey {
            case reason
        }

        public init(from decoder: Decoder) throws {
            let container = try decoder.container(keyedBy: CodingKeys.self)
            guard container.allKeys.count == 1, let key = container.allKeys.first else {
                throw DecodingError.dataCorrupted(
                    DecodingError.Context(
                        codingPath: decoder.codingPath,
                        debugDescription: "Expected exactly one JobRecord.State case"
                    )
                )
            }
            switch key {
            case .queued:
                _ = try container.nestedContainer(keyedBy: EmptyCodingKeys.self, forKey: .queued)
                self = .queued
            case .claimed:
                let nested = try container.nestedContainer(keyedBy: ClaimedCodingKeys.self, forKey: .claimed)
                let leaseUntil = try nested.decode(Date.self, forKey: .leaseUntil)
                let token = try nested.decodeIfPresent(UUID.self, forKey: .token) ?? UUID()
                self = .claimed(leaseUntil: leaseUntil, token: token)
            case .done:
                _ = try container.nestedContainer(keyedBy: EmptyCodingKeys.self, forKey: .done)
                self = .done
            case .failed:
                let nested = try container.nestedContainer(keyedBy: FailedCodingKeys.self, forKey: .failed)
                let reason = try nested.decode(String.self, forKey: .reason)
                self = .failed(reason: reason)
            }
        }

        public func encode(to encoder: Encoder) throws {
            var container = encoder.container(keyedBy: CodingKeys.self)
            switch self {
            case .queued:
                _ = container.nestedContainer(keyedBy: EmptyCodingKeys.self, forKey: .queued)
            case let .claimed(leaseUntil, token):
                var nested = container.nestedContainer(keyedBy: ClaimedCodingKeys.self, forKey: .claimed)
                try nested.encode(leaseUntil, forKey: .leaseUntil)
                try nested.encode(token, forKey: .token)
            case .done:
                _ = container.nestedContainer(keyedBy: EmptyCodingKeys.self, forKey: .done)
            case let .failed(reason):
                var nested = container.nestedContainer(keyedBy: FailedCodingKeys.self, forKey: .failed)
                try nested.encode(reason, forKey: .reason)
            }
        }
    }

    public let id: String
    public let payload: Payload
    public let enqueuedAt: Date
    /// How many times a worker has claimed this job.
    public private(set) var attempts: Int
    public private(set) var state: State

    public init(id: String, payload: Payload, enqueuedAt: Date, attempts: Int, state: State) {
        self.id = id
        self.payload = payload
        self.enqueuedAt = enqueuedAt
        self.attempts = attempts
        self.state = state
    }

    /// The active claim token when `state` is `.claimed`, or `nil` otherwise.
    public var claimToken: UUID? {
        if case let .claimed(_, token) = state { return token }
        return nil
    }

    /// The lease expiry date when `state` is `.claimed`, or `nil` otherwise.
    public var claimLeaseUntil: Date? {
        if case let .claimed(leaseUntil, _) = state { return leaseUntil }
        return nil
    }

    fileprivate mutating func setState(_ state: State) { self.state = state }
    fileprivate mutating func incrementAttempts() { attempts += 1 }
}

public enum JobQueueError: Error, Equatable, Sendable {
    case unknownJob(String)
    case notClaimed(String)
    /// The job is claimed under a newer lease token; this worker's claim was superseded.
    case leaseSuperseded(String)
    /// The queue file exists but cannot be decoded. Nothing is rewritten; move the file aside to recover.
    case corruptQueue(String)
}

/// A durable, first-in first-out job queue persisted as one atomically written JSON file.
///
/// Workers call ``claim(now:leaseSeconds:)``, then ``complete(_:token:)`` or ``fail(_:token:reason:retry:)``. A worker
/// that dies leaves its lease to expire, and the job is claimed again under a new token. Every mutation is persisted
/// before updating actor state or returning, so a failed save never leaves memory ahead of disk.
public actor JobQueue<Payload: Codable & Sendable> {
    private let fileURL: URL
    private var jobs: [JobRecord<Payload>]
    /// Attempts after which a failing job is no longer retried.
    public let maxAttempts: Int

    public init(fileURL: URL, maxAttempts: Int = 5) throws {
        self.fileURL = fileURL
        self.maxAttempts = max(1, maxAttempts)
        if FileManager.default.fileExists(atPath: fileURL.path) {
            do {
                jobs = try JSONDecoder().decode([JobRecord<Payload>].self, from: Data(contentsOf: fileURL))
            } catch {
                throw JobQueueError.corruptQueue(fileURL.lastPathComponent)
            }
        } else {
            jobs = []
        }
    }

    /// All jobs in enqueue order, for display and diagnostics.
    public var all: [JobRecord<Payload>] { jobs }

    /// Appends a job and returns its id.
    @discardableResult
    public func enqueue(_ payload: Payload, now: Date = Date()) throws -> String {
        var next = jobs
        let id = UUID().uuidString
        next.append(JobRecord(id: id, payload: payload, enqueuedAt: now, attempts: 0, state: .queued))
        try save(next)
        jobs = next
        return id
    }

    /// Claims the oldest queued job, or a job whose lease has expired. Returns `nil` when nothing is claimable.
    public func claim(now: Date = Date(), leaseSeconds: TimeInterval = 60) throws -> JobRecord<Payload>? {
        var next = jobs
        guard let index = next.firstIndex(where: { job in
            switch job.state {
            case .queued: true
            case let .claimed(leaseUntil, _): leaseUntil <= now
            case .done, .failed: false
            }
        }) else { return nil }
        next[index].setState(.claimed(leaseUntil: now.addingTimeInterval(leaseSeconds), token: UUID()))
        next[index].incrementAttempts()
        try save(next)
        jobs = next
        return next[index]
    }

    /// Marks a claimed job done if `token` matches its active claim.
    public func complete(_ id: String, token: UUID) throws {
        var next = jobs
        let index = try claimedIndex(id, token: token, in: next)
        next[index].setState(.done)
        try save(next)
        jobs = next
    }

    /// Ends a claimed job's attempt if `token` matches its active claim. With `retry` and attempts left,
    /// the job is queued again; otherwise it fails for good.
    public func fail(_ id: String, token: UUID, reason: String, retry: Bool) throws {
        var next = jobs
        let index = try claimedIndex(id, token: token, in: next)
        if retry && next[index].attempts < maxAttempts {
            next[index].setState(.queued)
        } else {
            next[index].setState(.failed(reason: reason))
        }
        try save(next)
        jobs = next
    }

    /// Removes finished jobs, done or failed, and returns how many were removed.
    @discardableResult
    public func purgeFinished() throws -> Int {
        var next = jobs
        let before = next.count
        next.removeAll { job in
            switch job.state {
            case .done, .failed: true
            case .queued, .claimed: false
            }
        }
        let removed = before - next.count
        guard removed > 0 else { return 0 }
        try save(next)
        jobs = next
        return removed
    }

    private func claimedIndex(_ id: String, token: UUID, in records: [JobRecord<Payload>]) throws -> Int {
        guard let index = records.firstIndex(where: { $0.id == id }) else { throw JobQueueError.unknownJob(id) }
        guard case let .claimed(_, currentToken) = records[index].state else { throw JobQueueError.notClaimed(id) }
        guard currentToken == token else { throw JobQueueError.leaseSuperseded(id) }
        return index
    }

    private func save(_ records: [JobRecord<Payload>]) throws {
        try FileManager.default.createDirectory(at: fileURL.deletingLastPathComponent(), withIntermediateDirectories: true)
        try JSONEncoder().encode(records).write(to: fileURL, options: .atomic)
    }
}
