import AVFoundation
import Foundation

public struct RecordingCheckpointManifest: Codable, Equatable, Sendable {
    public struct Chunk: Codable, Equatable, Sendable {
        public let index: Int
        public let fileName: String
        public let startSample: Int
        public let sampleCount: Int
        public let createdAt: Date
    }

    public let sessionID: String
    public let startedAt: Date
    public let sampleRate: Int
    public var chunks: [Chunk]
    public var isComplete: Bool
    public var lastUpdatedAt: Date
}

/// Crash journal for a recording in progress: one directory per session holding WAV chunks and a manifest.
public final class RecordingCheckpointStore: Sendable {
    private let root: URL

    public init(root: URL) {
        self.root = root
        try? FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
    }

    public func begin(sessionID: String, startedAt: Date = Date(), sampleRate: Int) throws {
        let directory = directory(for: sessionID)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let manifest = RecordingCheckpointManifest(
            sessionID: sessionID,
            startedAt: startedAt,
            sampleRate: sampleRate,
            chunks: [],
            isComplete: false,
            lastUpdatedAt: Date()
        )
        try write(manifest, for: sessionID)
    }

    public func appendChunk(
        sessionID: String,
        index: Int,
        startSample: Int,
        sampleCount: Int,
        fileName: String
    ) throws {
        guard sampleCount > 0 else { return }
        var manifest = try load(sessionID: sessionID)
        guard !manifest.isComplete,
              !manifest.chunks.contains(where: { $0.index == index }) else { return }
        manifest.chunks.append(.init(
            index: index,
            fileName: fileName,
            startSample: startSample,
            sampleCount: sampleCount,
            createdAt: Date()
        ))
        manifest.chunks.sort { $0.index < $1.index }
        manifest.lastUpdatedAt = Date()
        try write(manifest, for: sessionID)
    }

    public func complete(sessionID: String) throws {
        var manifest = try load(sessionID: sessionID)
        manifest.isComplete = true
        manifest.lastUpdatedAt = Date()
        try write(manifest, for: sessionID)
    }

    public func load(sessionID: String) throws -> RecordingCheckpointManifest {
        let data = try Data(contentsOf: manifestURL(for: sessionID))
        return try JSONDecoder().decode(RecordingCheckpointManifest.self, from: data)
    }

    public func chunkURL(sessionID: String, index: Int) -> URL {
        directory(for: sessionID).appendingPathComponent(
            "chunk-\(String(format: "%04d", index)).wav"
        )
    }

    public func recoverable() -> [RecordingCheckpointManifest] {
        storedManifests()
            .filter { !$0.isComplete && !$0.chunks.isEmpty }
            .sorted { $0.lastUpdatedAt > $1.lastUpdatedAt }
    }

    public func discardSealed(excluding activeSessionIDs: Set<String>) {
        for manifest in storedManifests()
        where !activeSessionIDs.contains(manifest.sessionID) && manifest.isComplete {
            remove(sessionID: manifest.sessionID)
        }
    }

    public func samples(of manifest: RecordingCheckpointManifest) -> [Float] {
        var samples: [Float] = []
        for chunk in manifest.chunks.sorted(by: { $0.index < $1.index }) {
            let url = chunkURL(sessionID: manifest.sessionID, index: chunk.index)
            guard let file = try? AVAudioFile(forReading: url),
                  let buffer = AVAudioPCMBuffer(
                    pcmFormat: file.processingFormat,
                    frameCapacity: AVAudioFrameCount(file.length)
                  ),
                  (try? file.read(into: buffer)) != nil,
                  let channel = buffer.floatChannelData?[0] else { continue }
            samples.append(contentsOf: UnsafeBufferPointer(start: channel, count: Int(buffer.frameLength)))
        }
        return samples
    }

    /// Discards sealed journals, then hands the newest interrupted one to `save`.
    /// The journal is removed only after `save` returns a file.
    public func recoverInterrupted(
        excluding activeSessionIDs: Set<String>,
        save: (_ samples: [Float], _ sessionID: String) -> URL?
    ) -> URL? {
        discardSealed(excluding: activeSessionIDs)
        guard let manifest = recoverable().first(where: { !activeSessionIDs.contains($0.sessionID) }) else {
            return nil
        }
        guard let url = save(samples(of: manifest), manifest.sessionID) else { return nil }
        remove(sessionID: manifest.sessionID)
        return url
    }

    private func storedManifests() -> [RecordingCheckpointManifest] {
        guard let sessions = try? FileManager.default.contentsOfDirectory(
            at: root,
            includingPropertiesForKeys: nil,
            options: [.skipsHiddenFiles]
        ) else { return [] }
        return sessions.compactMap { url in
            guard let id = url.lastPathComponent.removingPercentEncoding else { return nil }
            return try? load(sessionID: id)
        }
    }

    public func remove(sessionID: String) {
        try? FileManager.default.removeItem(at: directory(for: sessionID))
    }

    private func directory(for sessionID: String) -> URL {
        root.appendingPathComponent(sessionID, isDirectory: true)
    }

    private func manifestURL(for sessionID: String) -> URL {
        directory(for: sessionID).appendingPathComponent("manifest.json")
    }

    private func write(_ manifest: RecordingCheckpointManifest, for sessionID: String) throws {
        let data = try JSONEncoder().encode(manifest)
        try data.write(to: manifestURL(for: sessionID), options: .atomic)
    }
}
