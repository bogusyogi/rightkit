import Foundation

/// The retained samples of a capture in progress.
public protocol RecordingSampleSource: AnyObject, Sendable {
    var sampleCount: Int { get }
    func samples(from index: Int) -> [Float]
}

#if os(iOS)
extension WarmAudioCapture: RecordingSampleSource {}
#endif

/// Journals a long recording in chunks while it runs, and seals or removes the journal at the end.
@MainActor
public final class LongFormRecordingLifecycle {
    private let store: RecordingCheckpointStore
    private let checkpointInterval: TimeInterval
    private let sampleRate: Int
    private let record: @Sendable (String, [String: Any]) -> Void
    private var sessionID: String?
    private var nextSampleIndex = 0
    private var nextChunkIndex = 0
    private var issuedChunks: [(index: Int, start: Int, count: Int)] = []
    private var checkpointTask: Task<Void, Never>?
    private var pendingWrite: Task<Void, Never>?
    private var lastWrite: Task<Void, Never>?
    /// A journal written in full but left open until its audio or transcript is safe elsewhere.
    private var unsealedSessionID: String?
    private var finishingSessionID: String?
    private var finishingTail: Task<Void, Never>?
    private var lifecycleGeneration = 0

    public var activeSessionIDs: Set<String> {
        Set([sessionID, finishingSessionID].compactMap { $0 })
    }

    public init(store: RecordingCheckpointStore,
                checkpointInterval: TimeInterval = 30,
                sampleRate: Int = 16_000,
                record: @escaping @Sendable (String, [String: Any]) -> Void = { _, _ in }) {
        self.store = store
        self.checkpointInterval = checkpointInterval
        self.sampleRate = sampleRate
        self.record = record
    }

    public func start(sessionID: String, capture: any RecordingSampleSource) {
        cancelTask()
        self.sessionID = sessionID
        unsealedSessionID = nil
        nextSampleIndex = 0
        nextChunkIndex = 0
        issuedChunks = []
        lifecycleGeneration &+= 1
        pendingWrite = nil
        let store = self.store
        let sampleRate = self.sampleRate
        enqueueWrite {
            try? store.begin(
                sessionID: sessionID,
                startedAt: Date(),
                sampleRate: sampleRate
            )
        }
        let startedSessionID = sessionID
        let interval = checkpointInterval
        checkpointTask = Task { [weak self, weak capture] in
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: UInt64(interval * 1_000_000_000))
                guard !Task.isCancelled, let self, let capture else { return }
                self.checkpoint(capture: capture, sessionID: startedSessionID)
            }
        }
    }

    public func checkpoint(capture: any RecordingSampleSource, sessionID expected: String) {
        guard sessionID == expected else { return }
        let sampleCount = capture.sampleCount
        guard sampleCount > nextSampleIndex else { return }
        let samples = capture.samples(from: nextSampleIndex)
        write(samples: samples, startSample: nextSampleIndex)
    }

    /// - Parameter seal: false keeps the journal recoverable; call again with true to seal it.
    public func finish(samples: [Float], seal: Bool = true) async {
        guard let sessionID else {
            if seal, let unsealed = unsealedSessionID {
                unsealedSessionID = nil
                let store = self.store
                enqueueWrite { try? store.complete(sessionID: unsealed) }
                await pendingWrite?.value
            }
            return
        }
        cancelTask()
        if samples.count > nextSampleIndex {
            write(samples: Array(samples[nextSampleIndex...]), startSample: nextSampleIndex)
        }
        self.sessionID = nil
        finishingSessionID = sessionID
        let store = self.store
        let record = self.record
        let sampleRate = self.sampleRate
        let issued = issuedChunks
        issuedChunks = []
        let finishGeneration = lifecycleGeneration
        enqueueWrite {
            if let manifest = try? store.load(sessionID: sessionID) {
                let landed = Set(manifest.chunks.map(\.index))
                var repairFailed = false
                for chunk in issued where !landed.contains(chunk.index) {
                    let end = min(chunk.start + chunk.count, samples.count)
                    guard chunk.start < end else { continue }
                    let url = store.chunkURL(sessionID: sessionID, index: chunk.index)
                    do {
                        try PCMWavWriter.write(
                            samples: Array(samples[chunk.start..<end]),
                            sampleRate: sampleRate,
                            to: url
                        )
                        try store.appendChunk(
                            sessionID: sessionID,
                            index: chunk.index,
                            startSample: chunk.start,
                            sampleCount: end - chunk.start,
                            fileName: url.lastPathComponent
                        )
                        record("recording_checkpoint_repaired", [
                            "session_id": sessionID,
                            "chunk_index": chunk.index
                        ])
                    } catch {
                        repairFailed = true
                        record("recording_checkpoint_failed", [
                            "session_id": sessionID,
                            "chunk_index": chunk.index,
                            "attempt": "finish_repair",
                            "error": error.localizedDescription
                        ])
                    }
                }
                if seal, !repairFailed,
                   let sealed = try? store.load(sessionID: sessionID),
                   issued.allSatisfy({ chunk in
                       chunk.start >= samples.count || sealed.chunks.contains(where: {
                           $0.index == chunk.index &&
                               $0.startSample == chunk.start &&
                               $0.sampleCount == min(chunk.count, samples.count - chunk.start) &&
                               FileManager.default.fileExists(
                                   atPath: store.chunkURL(
                                       sessionID: sessionID, index: chunk.index
                                   ).path
                               )
                       })
                   }) {
                    do {
                        try store.complete(sessionID: sessionID)
                        record("recording_checkpoint_sealed", [
                            "session_id": sessionID
                        ])
                    } catch {
                        record("recording_checkpoint_failed", [
                            "session_id": sessionID,
                            "attempt": "finish_seal",
                            "error": error.localizedDescription
                        ])
                    }
                }
            }
        }
        if !seal { unsealedSessionID = sessionID }
        let finishTail = pendingWrite
        finishingTail = finishTail
        await finishTail?.value
        if lifecycleGeneration == finishGeneration {
            pendingWrite = nil
        }
        if finishingSessionID == sessionID {
            finishingSessionID = nil
            finishingTail = nil
        }
    }

    public func cancel() {
        cancelTask()
        let store = self.store
        let record = self.record
        if let sessionID {
            lifecycleGeneration &+= 1
            enqueueWrite {
                store.remove(sessionID: sessionID)
                record("recording_checkpoint_cancelled", [
                    "session_id": sessionID
                ])
            }
        } else if let sessionID = finishingSessionID, let finishTail = finishingTail {
            lifecycleGeneration &+= 1
            finishingSessionID = nil
            finishingTail = nil
            lastWrite = Task.detached(priority: .utility) {
                await finishTail.value
                store.remove(sessionID: sessionID)
                record("recording_checkpoint_cancelled", [
                    "session_id": sessionID
                ])
            }
        }
        sessionID = nil
        nextSampleIndex = 0
        nextChunkIndex = 0
        issuedChunks = []
        pendingWrite = nil
    }

    /// Waits for the last queued journal write.
    func drain() async {
        await lastWrite?.value
    }

    private func write(samples: [Float], startSample: Int) {
        guard let sessionID, !samples.isEmpty else { return }
        let index = nextChunkIndex
        issuedChunks.append((index: index, start: startSample, count: samples.count))
        nextSampleIndex += samples.count
        nextChunkIndex += 1
        let store = self.store
        let record = self.record
        let sampleRate = self.sampleRate
        let url = self.store.chunkURL(sessionID: sessionID, index: index)
        let sampleCount = samples.count
        enqueueWrite {
            do {
                try PCMWavWriter.write(
                    samples: samples,
                    sampleRate: sampleRate,
                    to: url
                )
                try store.appendChunk(
                    sessionID: sessionID,
                    index: index,
                    startSample: startSample,
                    sampleCount: sampleCount,
                    fileName: url.lastPathComponent
                )
            } catch {
                record("recording_checkpoint_failed", [
                    "session_id": sessionID,
                    "chunk_index": index,
                    "error": error.localizedDescription
                ])
            }
        }
    }

    private func enqueueWrite(_ work: @escaping @Sendable () -> Void) {
        let previous = pendingWrite
        let task = Task.detached(priority: .utility) {
            await previous?.value
            work()
        }
        pendingWrite = task
        lastWrite = task
    }

    private func cancelTask() {
        checkpointTask?.cancel()
        checkpointTask = nil
    }
}
