#if !os(watchOS)
import Foundation

public struct LocalGitRemote: Codable, Equatable, Identifiable, Sendable {
    public let name: String
    public let url: String?
    public var id: String { name }
}

public struct LocalGitDiscovery: Codable, Equatable, Sendable {
    public let path: String
    public let headBranch: String?
    public let defaultBranch: String?
    public let remotes: [LocalGitRemote]
}

public struct LocalGitFetchResult: Codable, Equatable, Sendable {
    public let remote: String
    public let remoteURL: String?
    public let receivedObjects: Int
    public let totalObjects: Int

    enum CodingKeys: String, CodingKey {
        case remote
        case remoteURL = "remoteUrl"
        case receivedObjects, totalObjects
    }
}

public struct LocalGitConflict: Codable, Equatable, Identifiable, Sendable {
    public let path: String
    public let base: String?
    public let ours: String?
    public let theirs: String?
    public let binary: Bool
    public var id: String { path }
}

public struct LocalGitConflictState: Codable, Equatable, Sendable {
    public let state: String
    public let conflicts: [LocalGitConflict]
}

public struct LocalGitMergeResult: Codable, Equatable, Sendable {
    public let state: String
    public let sha: String?
    public let conflicts: [String]?
}

public struct LocalGitStash: Codable, Equatable, Identifiable, Sendable {
    public let index: Int
    public let message: String
    public let id: String
}

public struct LocalGitTag: Codable, Equatable, Identifiable, Sendable {
    public let name: String
    public let target: String
    public let annotated: Bool
    public let message: String?
    public var id: String { name }
}

public struct LocalGitCommit: Codable, Equatable, Identifiable, Sendable {
    public let sha: String
    public let summary: String
    public let author: String
    public let email: String
    public let time: Int64
    public var id: String { sha }
}

public struct LocalGitLog: Codable, Equatable, Sendable {
    public let commits: [LocalGitCommit]
    public let hasMore: Bool
}

public struct LocalGitCommitFile: Codable, Equatable, Identifiable, Sendable {
    public let path: String
    public let status: String
    public let additions: Int
    public let deletions: Int
    public var id: String { path }
}

public struct LocalGitCommitDetail: Codable, Equatable, Sendable {
    public let sha: String
    public let message: String
    public let author: String
    public let email: String
    public let time: Int64
    public let parents: [String]
    public let files: [LocalGitCommitFile]
    public let diff: String
}

public struct LocalGitProgress: Codable, Equatable, Sendable {
    public let phase: String
    public let received: Int
    public let total: Int
    public let bytes: Int
}

public struct LocalGitLFSPointer: Codable, Equatable, Identifiable, Sendable {
    public let path: String
    public let oid: String
    public let size: UInt64
    public var id: String { path }
}

public struct LocalGitLFSScan: Codable, Equatable, Sendable {
    public let pointers: [LocalGitLFSPointer]
    public let totalDeclaredBytes: UInt64
}

public struct LocalGitLFSCandidate: Codable, Equatable, Identifiable, Sendable {
    public let path: String
    public let size: UInt64
    public var id: String { path }
}

public struct LocalGitLFSCandidates: Codable, Equatable, Sendable {
    public let minBytes: UInt64
    public let candidates: [LocalGitLFSCandidate]
}

public struct LocalGitLFSTrackResult: Codable, Equatable, Sendable {
    public let tracked: [LocalGitLFSPointer]
    public let totalBytes: UInt64
    public let maxBytes: UInt64
    public let attributesPath: String
}

public struct LocalGitLFSObjectResult: Codable, Equatable, Identifiable, Sendable {
    public let path: String
    public let oid: String
    public let size: UInt64
    public let hydrated: Bool
    public let objectPath: String?
    public let error: String?
    public var id: String { path }
}

public struct LocalGitLFSFetchResult: Codable, Equatable, Sendable {
    public let remote: String
    public let remoteURL: String
    public let requestedPaths: [String]
    public let objects: [LocalGitLFSObjectResult]
    public let totalDeclaredBytes: UInt64
    public let maxBytes: UInt64
    public let hydratedCount: Int
    public let failedCount: Int
    public let fetched: Bool
    public let partial: Bool

    enum CodingKeys: String, CodingKey {
        case remote
        case remoteURL = "remoteUrl"
        case requestedPaths, objects, totalDeclaredBytes, maxBytes
        case hydratedCount, failedCount, fetched, partial
    }
}

extension LocalGitStash {
    /// Git's own name for the entry stands in when it has no message.
    public var label: String { message.isEmpty ? "stash@{\(index)}" : message }
}
#endif
