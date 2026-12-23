import Combine
import Foundation
import RightKitFS

public struct Artifact: Identifiable, Codable, Sendable, Equatable {
    public let id: UUID
    public var title: String
    public var kind: JobKind
    public var sourceInput: String
    public var createdAt: Date
    /// Which ASR engine produced this transcript, when one did. Nil for OCR /
    /// PDF / article artifacts. Surfaced as a badge so engine comparisons read
    /// off the library instead of memory.
    public var asrEngine: ASREngine?

    public init(
        id: UUID,
        title: String,
        kind: JobKind,
        sourceInput: String,
        createdAt: Date,
        asrEngine: ASREngine? = nil
    ) {
        self.id = id
        self.title = title
        self.kind = kind
        self.sourceInput = sourceInput
        self.createdAt = createdAt
        self.asrEngine = asrEngine
    }
}

/// Whether the library on disk was read. Only a loaded or empty library is written to.
public enum ArtifactLibraryState: Equatable, Sendable {
    /// No index and no saved artifacts yet.
    case empty
    case loaded
    /// The index or an artifact folder could not be read; carries the error.
    case failed(String)

    public var isLoaded: Bool {
        if case .failed = self { return false }
        return true
    }
}

/// The host supplies the wording.
public enum ArtifactStoreError: Error, Equatable, Sendable {
    case libraryNotLoaded
    /// The index is damaged and the artifact folders cannot replace it.
    case indexNotRecoverable
}

/// The library: every finished job persists as a folder
/// `artifacts/<id>/` holding `text.txt` + `artifact.json`, plus a flat
/// `index.json` for listing. Files stay on disk until the user deletes them
/// (desktop parity). History is unlimited. A damaged index is rebuilt from the
/// folders and kept beside them as `index.json.damaged-<id>`.
@MainActor
public final class ArtifactStore: ObservableObject {
    @Published public private(set) var artifacts: [Artifact] = []
    @Published public private(set) var loadState: ArtifactLibraryState = .empty
    /// Ids the user deleted that sync has not yet stored a tombstone for. An item that is
    /// missing without being listed here was lost, not deleted.
    @Published public private(set) var recordedDeletions: Set<UUID> = []

    private let root: RightKitAppRoot
    private let folder: String
    private var indexPath: String { "\(folder)/index.json" }
    private var deletionsPath: String { "\(folder)/deletions.json" }
    private static let removedSuffix = ".deleted"

    public init(root: RightKitAppRoot, folder: String = "artifacts") {
        self.root = root
        self.folder = folder
        do {
            try load()
        } catch {
            loadState = .failed(String(describing: error))
        }
    }

    @discardableResult
    public func save(outcome: JobOutcome, job: Job) throws -> Artifact {
        guard loadState.isLoaded else { throw ArtifactStoreError.libraryNotLoaded }
        let artifact = Artifact(
            id: UUID(),
            title: outcome.title,
            kind: outcome.kind,
            sourceInput: outcome.sourceInput,
            createdAt: Date(),
            asrEngine: outcome.asrEngine
        )
        do {
            try root.atomicWrite(Data(outcome.text.utf8), to: relativePath(for: artifact.id, "text.txt"))
            try root.atomicWrite(
                try JSONEncoder.ingestStable.encode(artifact),
                to: relativePath(for: artifact.id, "artifact.json")
            )
            try writeIndex([artifact] + artifacts)
        } catch {
            try? root.remove("\(folder)/\(artifact.id.uuidString)")
            throw error
        }
        return artifact
    }

    public func artifact(id: UUID) -> Artifact? {
        artifacts.first { $0.id == id }
    }

    /// Artifacts whose title or source contains `query`, ignoring case; all of them for a blank query.
    public func matching(_ query: String) -> [Artifact] {
        let trimmed = query.trimmingCharacters(in: .whitespaces)
        guard !trimmed.isEmpty else { return artifacts }
        return artifacts.filter {
            $0.title.localizedCaseInsensitiveContains(trimmed)
                || $0.sourceInput.localizedCaseInsensitiveContains(trimmed)
        }
    }

    public func text(for artifact: Artifact) -> String {
        (try? String(contentsOf: textFileURL(for: artifact), encoding: .utf8)) ?? ""
    }

    public func textFileURL(for artifact: Artifact) -> URL {
        let rel = relativePath(for: artifact.id, "text.txt")
        return (try? root.path(rel)) ?? root.root.appendingPathComponent(rel)
    }

    public func delete(_ artifact: Artifact) throws {
        guard loadState.isLoaded else { throw ArtifactStoreError.libraryNotLoaded }
        let entry = "\(folder)/\(artifact.id.uuidString)"
        let removed = entry + Self.removedSuffix
        let earlier = recordedDeletions
        try writeRecordedDeletions(earlier.union([artifact.id]))
        // The rename commits the deletion: a later load finishes it if the index write fails.
        if root.exists(entry) {
            do {
                try root.remove(removed)
                try FileManager.default.moveItem(at: try root.path(entry), to: try root.path(removed))
            } catch {
                try? writeRecordedDeletions(earlier)
                throw error
            }
        }
        try writeIndex(artifacts.filter { $0.id != artifact.id })
        try? root.remove(removed)
    }

    /// Called once sync has stored the tombstones for `ids`.
    public func clearRecordedDeletions(_ ids: Set<UUID>) throws {
        guard loadState.isLoaded else { throw ArtifactStoreError.libraryNotLoaded }
        guard !recordedDeletions.isDisjoint(with: ids) else { return }
        try writeRecordedDeletions(recordedDeletions.subtracting(ids))
    }

    // MARK: - Internals

    private func relativePath(for id: UUID, _ file: String) -> String {
        "\(folder)/\(id.uuidString)/\(file)"
    }

    /// Also repairs what a failed index write left behind: a folder the index omits is added
    /// back, and a folder `delete` renamed leaves the index.
    private func load() throws {
        try root.dataDir(folder)
        if let record = try root.readData(deletionsPath) {
            recordedDeletions = Set(try JSONDecoder().decode([UUID].self, from: record))
        }
        let names = try root.list(folder)
        let removals = names.filter { $0.hasSuffix(Self.removedSuffix) }
        let removed = Set(removals.compactMap { UUID(uuidString: String($0.dropLast(Self.removedSuffix.count))) })
        let index = try root.readData(indexPath)
        if let index, let decoded = try? JSONDecoder.ingestStable.decode([Artifact].self, from: index) {
            let listed = Set(decoded.map(\.id))
            let omitted = try names.compactMap { name -> Artifact? in
                guard let id = UUID(uuidString: name), !listed.contains(id) else { return nil }
                return try readArtifact(id, folderName: name)
            }
            let kept = decoded.filter { !removed.contains($0.id) }
            if omitted.isEmpty, kept.count == decoded.count {
                artifacts = decoded
                loadState = .loaded
            } else {
                try writeIndex((kept + omitted).sorted { $0.createdAt > $1.createdAt })
            }
        } else {
            try rebuild(names, indexIsDamaged: index != nil)
        }
        for name in removals { try? root.remove("\(folder)/\(name)") }
    }

    /// The list from the artifact folders, or a throw when any of them cannot be read.
    private func rebuild(_ names: [String], indexIsDamaged: Bool) throws {
        var found: [Artifact] = []
        for name in names {
            guard let id = UUID(uuidString: name) else { continue }
            if let artifact = try readArtifact(id, folderName: name) {
                found.append(artifact)
            } else if indexIsDamaged {
                throw ArtifactStoreError.indexNotRecoverable
            }
        }
        if found.isEmpty {
            // A damaged index with nothing to rebuild it from is not an empty library.
            if indexIsDamaged { throw ArtifactStoreError.indexNotRecoverable }
            loadState = .empty
            return
        }
        if indexIsDamaged { try root.moveAside(indexPath, suffix: ".damaged-\(UUID().uuidString)") }
        try writeIndex(found.sorted { $0.createdAt > $1.createdAt })
    }

    /// Nil when the folder has no `artifact.json`: a save that never finished.
    private func readArtifact(_ id: UUID, folderName: String) throws -> Artifact? {
        guard let data = try root.readData("\(folder)/\(folderName)/artifact.json") else { return nil }
        let artifact = try JSONDecoder.ingestStable.decode(Artifact.self, from: data)
        guard artifact.id == id else { throw ArtifactStoreError.indexNotRecoverable }
        return artifact
    }

    private func writeRecordedDeletions(_ next: Set<UUID>) throws {
        let data = try JSONEncoder().encode(next.map(\.uuidString).sorted())
        try root.atomicWrite(data, to: deletionsPath)
        recordedDeletions = next
    }

    private func writeIndex(_ next: [Artifact]) throws {
        try root.atomicWrite(try JSONEncoder.ingestStable.encode(next), to: indexPath)
        artifacts = next
        loadState = .loaded
    }
}
