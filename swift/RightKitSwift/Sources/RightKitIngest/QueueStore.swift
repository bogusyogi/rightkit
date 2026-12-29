#if canImport(UIKit) && !os(watchOS)
import Combine
import Foundation
import RightKitFS

/// What happened when a job was handed to the user's Mac.
public enum MacDispatchOutcome: Sendable, Equatable {
    case queued(requestID: String)
    /// Carries the host's wording for why the job could not be handed over.
    case unavailable(message: String)
}

/// Progress of a handed-over request as the Mac reports it.
public enum MacRequestStatus: Sendable, Equatable {
    case queued, running, failed, cancelled, done
}

/// The universal queue. One serial worker, persisted to `queue.json` in the app
/// container so crashes and relaunches don't lose work — a corrupt queue file is renamed
/// `.corrupt-<ts>` instead of silently dropping all jobs (desktop parity).
@MainActor
public final class QueueStore: ObservableObject {
    @Published public private(set) var jobs: [Job] = []

    private let root: RightKitAppRoot
    private let artifacts: ArtifactStore
    private let configuration: IngestConfiguration
    private let resolver: RemoteAudioResolver
    private var worker: Task<Void, Never>?
    /// The in-flight extraction for the job currently running, so cancel and
    /// delete can actually stop the work instead of letting it run to a
    /// discarded result. Network stages abort promptly (URLSession propagates
    /// cancellation); a transcription already inside Core ML finishes its
    /// pass, and the runner's between-stage checks stop it there.
    private var runningJobID: UUID?
    private var runningTask: Task<JobOutcome, Error>?
    /// Active async Mac dispatch attempt token per job id. Cancel/remove/retry invalidates the token
    /// so a returning `macDispatcher` call cannot overwrite the new state and cancels any accepted remote request.
    private var activeMacDispatches: [UUID: UUID] = [:]
    /// Set when `queue.json` exists but was neither read nor set aside; it is then never
    /// written over.
    private var persistBlocked = false

    /// Read when a job starts. Set it right after `init`: jobs recovered from an earlier run start on the
    /// next turn of the main actor.
    public var contextProvider: @MainActor () -> JobContext = {
        JobContext(parakeetModel: nil)
    }

    /// Hands Mac-bound jobs (`JobKind.needsDesktopPipeline`) to the host's queue.
    /// Nil = feature not wired (unit tests, previews) and
    /// behaviour holds: the runner refuses the job with a specific error.
    public var macDispatcher: (@MainActor (Job) async -> MacDispatchOutcome)?
    /// Told when the user cancels/removes a job still waiting on the Mac.
    public var macCancelHandler: (@MainActor (String) -> Void)?

    public var queueFileURL: URL { (try? root.path("queue.json")) ?? root.root.appendingPathComponent("queue.json") }
    /// Imported local files (from the file picker or the share extension)
    /// are copied here so jobs survive relaunch without security scopes.
    public var importsDirectory: URL {
        (try? root.dataDir("imports")) ?? root.root.appendingPathComponent("imports", isDirectory: true)
    }

    /// On-disk URL of a job's imported source file, if it still exists (it
    /// persists until the job is removed). Nil for URL/paste jobs.
    public func importedFileURL(for job: Job) -> URL? {
        guard let name = job.importedFileName else { return nil }
        let url = importsDirectory.appendingPathComponent(name)
        return FileManager.default.fileExists(atPath: url.path) ? url : nil
    }

    public init(
        root: RightKitAppRoot,
        artifacts: ArtifactStore,
        configuration: IngestConfiguration,
        resolver: @escaping RemoteAudioResolver
    ) {
        self.configuration = configuration
        self.resolver = resolver
        self.root = root
        self.artifacts = artifacts
        _ = try? root.dataDir("imports")
        recover()
    }

    // MARK: - Enqueue

    /// Paste-a-URL / typed-input path.
    /// The `add` methods return true once the job is stored on disk.
    @discardableResult
    public func add(input: String) -> Bool {
        let kind = SourceDetect.classify(input)
        return enqueue(Job(input: input, kind: kind))
    }

    /// Plain text with no source to fetch: it becomes a finished Library item as-is.
    @discardableResult
    public func addText(_ text: String) -> Bool {
        enqueue(Job(input: text, kind: .text))
    }

    /// Clipboard / received text: a single http(s) link goes through the normal
    /// classifier, anything else is kept as text.
    @discardableResult
    public func addPasted(_ text: String) -> Bool {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        let isLink = !trimmed.contains(where: \.isWhitespace)
            && (trimmed.lowercased().hasPrefix("http://") || trimmed.lowercased().hasPrefix("https://"))
        return isLink ? add(input: trimmed) : addText(trimmed)
    }

    /// File-picker / share-extension path. Copies the file into the app
    /// container (the caller is responsible for any security scope).
    @discardableResult
    public func addImportedFile(at url: URL, originalName: String? = nil) -> Bool {
        let name = "\(UUID().uuidString)-\(Self.storedName(originalName ?? url.lastPathComponent))"
        // The same file tried again replaces the card of its earlier failure.
        jobs.removeAll {
            $0.stage == .error && $0.kind == .localFile && $0.importedFileName == nil
                && $0.input == url.lastPathComponent
        }
        do {
            try root.copyVerified(from: url, to: "imports/\(name)")
        } catch {
            var job = Job(input: url.lastPathComponent, kind: .localFile)
            job.stage = .error
            job.error = configuration.text(.importFailed(error.localizedDescription))
            jobs.insert(job, at: 0)
            persist()
            return false
        }
        return enqueue(Job(input: originalName ?? url.lastPathComponent, kind: .localFile, importedFileName: name))
    }

    public func retry(_ id: UUID) {
        guard let index = jobs.firstIndex(where: { $0.id == id }) else { return }
        activeMacDispatches.removeValue(forKey: id)
        jobs[index].stage = .queued
        jobs[index].pct = 0
        jobs[index].error = nil
        jobs[index].macRequestID = nil
        jobs[index].macDetail = nil
        persist()
        pump()
    }

    public func remove(_ id: UUID) {
        guard let index = jobs.firstIndex(where: { $0.id == id }) else { return }
        let hadActiveDispatch = activeMacDispatches.removeValue(forKey: id) != nil
        if id == runningJobID { runningTask?.cancel() }
        if !hadActiveDispatch,
           (jobs[index].stage == .queuedOnMac || jobs[index].stage == .queued),
           let requestID = jobs[index].macRequestID {
            macCancelHandler?(requestID)
        }
        if let name = jobs[index].importedFileName {
            try? FileManager.default.removeItem(at: importsDirectory.appendingPathComponent(name))
        }
        jobs.remove(at: index)
        persist()
    }

    /// Stop a running (or still-queued) job without deleting the row. The row
    /// moves to `.cancelled`, keeps its imported file, and can be retried.
    public func cancel(_ id: UUID) {
        guard let index = jobs.firstIndex(where: { $0.id == id }) else { return }
        let hadActiveDispatch = activeMacDispatches.removeValue(forKey: id) != nil
        if hadActiveDispatch {
            jobs[index].stage = .cancelled
            jobs[index].pct = 0
            jobs[index].macDetail = nil
            persist()
            return
        }
        switch jobs[index].stage {
        case .queued:
            if let requestID = jobs[index].macRequestID { macCancelHandler?(requestID) }
            jobs[index].stage = .cancelled
            jobs[index].macDetail = nil
            persist()
        case .detecting, .downloading, .transcribing, .writing:
            if id == runningJobID { runningTask?.cancel() }
        case .queuedOnMac:
            if let requestID = jobs[index].macRequestID { macCancelHandler?(requestID) }
            jobs[index].stage = .cancelled
            jobs[index].macDetail = nil
            persist()
        case .done, .error, .cancelled:
            break
        }
    }

    // MARK: - Worker

    private func enqueue(_ job: Job) -> Bool {
        jobs.insert(job, at: 0)
        guard persist() else {
            // The caller keeps its own copy and offers it again: nothing of this one stays.
            jobs.removeAll { $0.id == job.id }
            if let name = job.importedFileName {
                try? FileManager.default.removeItem(at: importsDirectory.appendingPathComponent(name))
            }
            return false
        }
        configuration.record("job_enqueued", ["kind": job.kind.rawValue])
        pump()
        return true
    }

    /// The copy's temporary file adds 45 bytes to a name the file system caps at 255, and the copy
    /// itself leads with a 37-byte id.
    private static func storedName(_ original: String) -> String {
        let limit = 150
        guard original.utf8.count > limit else { return original }
        let ending = (original as NSString).pathExtension
        let suffix = ending.isEmpty || ending.utf8.count > 16 ? "" : ".\(ending)"
        var stem = original.dropLast(suffix.count)
        while stem.utf8.count + suffix.utf8.count > limit { stem = stem.dropLast() }
        return "\(stem)\(suffix)"
    }

    private func pump() {
        guard worker == nil else { return }
        guard jobs.contains(where: { $0.stage == .queued }) else { return }
        worker = Task { [weak self] in
            await self?.drainQueued()
            self?.worker = nil
        }
    }

    private func drainQueued() async {
        while let index = jobs.firstIndex(where: { $0.stage == .queued }) {
            var job = jobs[index]
            // What the phone cannot run goes to the Mac (or gets the
            // host's reason why it could not). Decided by the
            // existing classifier, not by user choice.
            if job.kind.needsDesktopPipeline, let dispatcher = macDispatcher {
                switch await dispatchToMac(&job, dispatcher: dispatcher) {
                case .apply:
                    replace(job)
                case .superseded:
                    break
                case .persistFailed:
                    return
                }
                continue
            }
            let fileURL = job.importedFileName.map { importsDirectory.appendingPathComponent($0) }
            let context = contextProvider()
            let resolver = resolver
            let configuration = configuration
            let task = Task { [weak self] in
                try await JobRunner.run(
                    job: job,
                    context: context,
                    importedFileURL: fileURL,
                    resolver: resolver,
                    configuration: configuration
                ) { stage, pct in
                    self?.update(job.id) { $0.stage = stage; $0.pct = pct }
                }
            }
            runningJobID = job.id
            runningTask = task
            var shouldReplace = true
            var shouldAbortDrain = false
            do {
                let outcome = try await task.value
                let artifact = try artifacts.save(outcome: outcome, job: job)
                job.stage = .done
                job.pct = 1
                job.title = outcome.title
                job.artifactID = artifact.id
                configuration.record("job_done", [
                    "kind": job.kind.rawValue,
                    "engine": outcome.asrEngine?.rawValue ?? "none",
                ])
            } catch is CancellationError {
                job.stage = .cancelled
                job.pct = 0
                job.error = nil
                configuration.record("job_cancelled", ["kind": job.kind.rawValue])
            } catch let error as URLError where error.code == .cancelled {
                job.stage = .cancelled
                job.pct = 0
                job.error = nil
                configuration.record("job_cancelled", ["kind": job.kind.rawValue])
            } catch let error where macDispatcher != nil && Self.shouldFallBackToMac(after: error, kind: job.kind) {
                // Private / sign-in-only post: needs the Mac's signed-in
                // browser profile, so hand it to the Mac instead of failing.
                runningJobID = nil
                runningTask = nil
                if let dispatcher = macDispatcher {
                    switch await dispatchToMac(&job, dispatcher: dispatcher) {
                    case .apply:
                        shouldReplace = true
                    case .superseded:
                        shouldReplace = false
                    case .persistFailed:
                        shouldReplace = false
                        shouldAbortDrain = true
                    }
                }
            } catch {
                job.stage = .error
                job.error = error.localizedDescription
                configuration.record("job_error", ["kind": job.kind.rawValue])
            }
            runningJobID = nil
            runningTask = nil
            // A deleted-while-running job is gone from `jobs`; replace() is a
            // no-op for it by construction.
            if shouldReplace {
                replace(job)
            }
            if shouldAbortDrain {
                return
            }
        }
    }

    private enum MacDispatchResult {
        case apply
        case superseded
        case persistFailed
    }

    private func dispatchToMac(
        _ job: inout Job,
        dispatcher: @MainActor (Job) async -> MacDispatchOutcome
    ) async -> MacDispatchResult {
        guard let index = jobs.firstIndex(where: { $0.id == job.id }),
              jobs[index].stage != .cancelled else {
            return .superseded
        }
        let previousRequestID = jobs[index].macRequestID
        if job.macRequestID == nil {
            let requestID = previousRequestID ?? UUID().uuidString.lowercased()
            job.macRequestID = requestID
            jobs[index].macRequestID = requestID
            guard persist() else {
                jobs[index].macRequestID = previousRequestID
                job.macRequestID = previousRequestID
                return .persistFailed
            }
        }
        let attempt = UUID()
        activeMacDispatches[job.id] = attempt
        let outcome = await dispatcher(job)
        let stillActive = activeMacDispatches[job.id] == attempt
        if stillActive {
            activeMacDispatches.removeValue(forKey: job.id)
        }
        let liveJob = jobs.first(where: { $0.id == job.id })
        guard stillActive, let liveJob, liveJob.stage != .cancelled else {
            if case .queued(let requestID) = outcome {
                macCancelHandler?(requestID)
            }
            return .superseded
        }
        applyMacOutcome(outcome, to: &job)
        return .apply
    }

    private func update(_ id: UUID, _ mutate: (inout Job) -> Void) {
        guard let index = jobs.firstIndex(where: { $0.id == id }) else { return }
        mutate(&jobs[index])
    }

    private func replace(_ job: Job) {
        guard let index = jobs.firstIndex(where: { $0.id == job.id }) else { return }
        jobs[index] = job
        persist()
    }

    // MARK: - Mac queue

    private func applyMacOutcome(_ outcome: MacDispatchOutcome, to job: inout Job) {
        switch outcome {
        case .queued(let requestID):
            job.stage = .queuedOnMac
            job.pct = 0
            job.error = nil
            job.macRequestID = requestID
            job.macDetail = nil
            configuration.record("job_queued_on_mac", ["kind": job.kind.rawValue])
        case .unavailable(let message):
            job.stage = .error
            job.error = message
            configuration.record("job_needs_mac", ["kind": job.kind.rawValue])
        }
    }

    public func job(forMacRequest requestID: String) -> Job? {
        jobs.first { $0.macRequestID == requestID }
    }

    /// Mac reported progress/failure for a request this phone submitted.
    public func applyMacStatus(requestID: String, status: MacRequestStatus, detail: String?) {
        guard let index = jobs.firstIndex(where: { $0.macRequestID == requestID }),
              jobs[index].stage == .queuedOnMac else { return }
        switch status {
        case .queued:
            jobs[index].macDetail = configuration.text(.remoteQueued)
        case .running:
            jobs[index].macDetail = detail ?? configuration.text(.remoteRunning)
        case .failed:
            jobs[index].stage = .error
            jobs[index].error = detail ?? configuration.text(.remoteFailed)
            jobs[index].macDetail = nil
        case .cancelled:
            jobs[index].stage = .cancelled
            jobs[index].macDetail = nil
        case .done:
            jobs[index].macDetail = configuration.text(.remoteDone)
        }
        persist()
    }

    /// The transcript for a Mac-run request arrived and is saved locally.
    public func completeFromMac(requestID: String, artifact: Artifact) {
        guard let index = jobs.firstIndex(where: { $0.macRequestID == requestID }) else { return }
        jobs[index].stage = .done
        jobs[index].pct = 1
        jobs[index].title = artifact.title
        jobs[index].artifactID = artifact.id
        jobs[index].error = nil
        jobs[index].macDetail = nil
        persist()
    }

    /// A public-post capture that hit a login wall is a private/sign-in-only
    /// post: it needs the Mac's signed-in browser profile, so it falls back to
    /// the Mac instead of failing. Only the explicit wall error qualifies;
    /// every other extractor error stays a normal on-device failure.
    static func shouldFallBackToMac(after error: Error, kind: JobKind) -> Bool {
        guard kind == .carousel || kind == .instagramPostMaybe || kind == .threads else { return false }
        return (error as? IngestError)?.reason == .loginWall
    }

    // MARK: - Persistence

    @discardableResult
    private func persist() -> Bool {
        guard !persistBlocked else {
            configuration.record("queue_persist_failed", [:])
            return false
        }
        do {
            let data = try JSONEncoder.ingestStable.encode(jobs)
            try root.atomicWrite(data, to: "queue.json")
            return true
        } catch {
            configuration.record("queue_persist_failed", [:])
            return false
        }
    }

    private func recover() {
        let url = queueFileURL
        guard FileManager.default.fileExists(atPath: url.path) else { return }
        let data: Data
        do { data = try Data(contentsOf: url) } catch {
            persistBlocked = true
            configuration.record("queue_unreadable", [:])
            return
        }
        do {
            var recovered = try JSONDecoder.ingestStable.decode([Job].self, from: data)
            // Anything mid-flight when the app died goes back to queued.
            for index in recovered.indices where ![JobStage.done, .error, .cancelled, .queuedOnMac].contains(recovered[index].stage) {
                recovered[index].stage = .queued
                recovered[index].pct = 0
            }
            jobs = recovered
            pump()
        } catch {
            let stamp = Int(Date().timeIntervalSince1970)
            do {
                try root.moveAside("queue.json", suffix: ".corrupt-\(stamp)")
                configuration.record("queue_corrupt_renamed", [:])
            } catch {
                persistBlocked = true
                configuration.record("queue_unreadable", [:])
            }
        }
    }
}
#endif
