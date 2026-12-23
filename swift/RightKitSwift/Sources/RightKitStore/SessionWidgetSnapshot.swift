// The session summary an app publishes to its widgets through an app group. The host names the group
// and keys, words the groups and reloads its timelines.
import Foundation

public enum SessionInboxGroup: String, CaseIterable, Sendable {
    case needsYou, working, settled
}

public struct WidgetSession: Codable, Equatable, Hashable, Identifiable, Sendable {
    public let id: String
    public let title: String
    public let project: String?
    public let needsAttention: Bool
    public let isWorking: Bool?
    public let updatedAt: String?

    public init(
        id: String,
        title: String,
        project: String? = nil,
        needsAttention: Bool = false,
        isWorking: Bool? = nil,
        updatedAt: String? = nil
    ) {
        self.id = id
        self.title = title
        self.project = project
        self.needsAttention = needsAttention
        self.isWorking = isWorking
        self.updatedAt = updatedAt
    }

    public var group: SessionInboxGroup {
        if needsAttention { return .needsYou }
        return isWorking == true ? .working : .settled
    }
}

public struct WidgetSnapshot: Codable, Equatable, Sendable {
    public static let currentVersion = 1
    public static let maxAge: TimeInterval = 60 * 60
    public static let maxSessions = 6

    public let version: Int
    public let generatedAt: Date
    public let runtimeLabel: String?
    public let attentionCount: Int
    public let workingCount: Int
    public let settledCount: Int
    public let recentSessions: [WidgetSession]

    public static let empty = WidgetSnapshot(
        generatedAt: .distantPast,
        runtimeLabel: nil,
        attentionCount: 0,
        recentSessions: []
    )

    public init(
        generatedAt: Date = Date(),
        runtimeLabel: String? = nil,
        attentionCount: Int = 0,
        workingCount: Int = 0,
        settledCount: Int = 0,
        recentSessions: [WidgetSession] = []
    ) {
        version = Self.currentVersion
        self.generatedAt = generatedAt
        self.runtimeLabel = runtimeLabel
        self.attentionCount = max(0, attentionCount)
        self.workingCount = max(0, workingCount)
        self.settledCount = max(0, settledCount)
        self.recentSessions = Array(recentSessions.prefix(Self.maxSessions))
    }

    public func count(in group: SessionInboxGroup) -> Int {
        switch group {
        case .needsYou: return attentionCount
        case .working: return workingCount
        case .settled: return settledCount
        }
    }

    public var isEmpty: Bool { recentSessions.isEmpty && attentionCount == 0 }

    public func isStale(at date: Date = Date(), maxAge: TimeInterval = Self.maxAge) -> Bool {
        generatedAt == .distantPast || date.timeIntervalSince(generatedAt) > maxAge
    }

    private enum CodingKeys: String, CodingKey {
        case version, generatedAt, runtimeLabel, attentionCount, workingCount, settledCount, recentSessions
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        version = (try? container.decode(Int.self, forKey: .version)) ?? Self.currentVersion
        generatedAt = (try? container.decode(Date.self, forKey: .generatedAt)) ?? .distantPast
        runtimeLabel = try? container.decodeIfPresent(String.self, forKey: .runtimeLabel)
        attentionCount = max(0, (try? container.decode(Int.self, forKey: .attentionCount)) ?? 0)
        workingCount = max(0, (try? container.decode(Int.self, forKey: .workingCount)) ?? 0)
        settledCount = max(0, (try? container.decode(Int.self, forKey: .settledCount)) ?? 0)
        recentSessions = Array((try? container.decode([WidgetSession].self, forKey: .recentSessions))?.prefix(Self.maxSessions) ?? [])
    }
}

public enum WidgetSnapshotStoreError: Error {
    case appGroupUnavailable
    case invalidSnapshot
}

public struct WidgetSnapshotRecord: RevisionedState {
    public var revision: UInt64 = 0
    public var updatedAt: Date = .distantPast
    public var snapshot: WidgetSnapshot = .empty

    public init() {}
}

public struct SessionWidgetSnapshotStore: Sendable {
    public let appGroupIdentifier: String
    public let snapshotKey: String
    public let legacySnapshotKey: String
    private let reload: @Sendable () -> Void

    public init(
        appGroupIdentifier: String,
        snapshotKey: String,
        legacySnapshotKey: String,
        reloadTimelines: @escaping @Sendable () -> Void
    ) {
        self.appGroupIdentifier = appGroupIdentifier
        self.snapshotKey = snapshotKey
        self.legacySnapshotKey = legacySnapshotKey
        reload = reloadTimelines
    }

    public func load(defaults: UserDefaults? = nil) throws -> WidgetSnapshot {
        let store = try revisionedStore(defaults: defaults)
        if let record = store.snapshot { return record.snapshot }
        let resolved = try resolvedDefaults(defaults)
        guard let data = resolved.data(forKey: legacySnapshotKey) else { return .empty }
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        guard let snapshot = try? decoder.decode(WidgetSnapshot.self, from: data) else {
            throw WidgetSnapshotStoreError.invalidSnapshot
        }
        return snapshot
    }

    public func write(
        sessions: [WidgetSession],
        attentionSessionIDs: Set<String> = [],
        workingSessionIDs: Set<String> = [],
        runtimeLabel: String? = nil,
        generatedAt: Date = Date(),
        defaults: UserDefaults? = nil,
        reloadTimelines: Bool = true
    ) throws {
        let projected = sessions.prefix(WidgetSnapshot.maxSessions).map { session in
            WidgetSession(
                id: session.id,
                title: session.title,
                project: session.project,
                needsAttention: attentionSessionIDs.contains(session.id),
                isWorking: workingSessionIDs.contains(session.id),
                updatedAt: session.updatedAt
            )
        }
        let attentionCount = sessions.filter { attentionSessionIDs.contains($0.id) }.count
        let workingCount = sessions.filter {
            !attentionSessionIDs.contains($0.id) && workingSessionIDs.contains($0.id)
        }.count
        let snapshot = WidgetSnapshot(
            generatedAt: generatedAt,
            runtimeLabel: runtimeLabel,
            attentionCount: attentionCount,
            workingCount: workingCount,
            settledCount: sessions.count - attentionCount - workingCount,
            recentSessions: Array(projected)
        )
        try write(snapshot, defaults: defaults, reloadTimelines: reloadTimelines)
    }

    public func write(
        _ snapshot: WidgetSnapshot,
        defaults: UserDefaults? = nil,
        reloadTimelines: Bool = true
    ) throws {
        let store = try revisionedStore(defaults: defaults)
        try store.write { record in
            record.snapshot = snapshot
        }
        guard reloadTimelines else { return }
        reload()
    }

    private func revisionedStore(defaults: UserDefaults?) throws -> RevisionedStateStore<WidgetSnapshotRecord> {
        let resolved = try resolvedDefaults(defaults)
        var configuration = AppGroupConfiguration(groupID: appGroupIdentifier, defaultsOverride: resolved)
        if defaults != nil {
            configuration.lockDirectory = FileManager.default.temporaryDirectory
        }
        return RevisionedStateStore<WidgetSnapshotRecord>(configuration: configuration, key: snapshotKey)
    }

    private func resolvedDefaults(_ defaults: UserDefaults?) throws -> UserDefaults {
        if let defaults { return defaults }
        guard let shared = UserDefaults(suiteName: appGroupIdentifier) else {
            throw WidgetSnapshotStoreError.appGroupUnavailable
        }
        return shared
    }
}
