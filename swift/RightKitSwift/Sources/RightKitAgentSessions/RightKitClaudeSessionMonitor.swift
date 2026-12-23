#if os(macOS)
import AppKit
import Combine
import Foundation
import RightKitSystem
import RightKitWatch

@MainActor
public final class RightKitClaudeSessionMonitor: ObservableObject, RightKitAgentActivityMonitor {
    @Published public private(set) var sessions: [RightKitAgentSession] = []
    public var sessionsPublisher: AnyPublisher<[RightKitAgentSession], Never> { $sessions.eraseToAnyPublisher() }

    private let directory: URL
    private let livenessInterval: TimeInterval
    private let transcripts: RightKitClaudeTranscriptReader?
    private let cadence: RightKitActivityCadence
    private let labels: () -> RightKitClaudeSurfaceLabels
    private let report: (_ directory: URL, _ summary: String) -> Void

    public var ignoredPIDs: () -> Set<Int32> = { [] }

    public var ignoredWorkingDirectories: Set<String> = []

    public var ownership: RightKitClaudeSessionOwnership?

    private var watcher: RightKitWatcher?
    private var livenessTimer: Timer?
    private var timerSeconds: TimeInterval = 0
    private var debounce: DispatchWorkItem?
    private var revealObserver: NSObjectProtocol?
    private let readQueue: DispatchQueue

    public init(
        directory: URL,
        projects: URL? = nil,
        livenessInterval: TimeInterval = 2,
        queueLabel: String,
        cadence: RightKitActivityCadence,
        labels: @escaping () -> RightKitClaudeSurfaceLabels,
        report: @escaping (_ directory: URL, _ summary: String) -> Void = { _, _ in }
    ) {
        self.directory = directory
        self.livenessInterval = livenessInterval
        self.transcripts = projects.map { RightKitClaudeTranscriptReader(projects: $0) }
        self.readQueue = DispatchQueue(label: queueLabel, qos: .utility)
        self.cadence = cadence
        self.labels = labels
        self.report = report
    }

    public func start() {
        stop()
        rescan(remembering: true)
        watchDirectory()
        startLivenessTimer()
        revealObserver = NotificationCenter.default.addObserver(
            forName: cadence.revealed, object: nil, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.rescan(remembering: true) }
        }
    }

    private func startLivenessTimer(active: Bool = false) {
        let seconds = cadence.seconds(active ? livenessInterval : livenessInterval * 1.5)
        if livenessTimer != nil, timerSeconds == seconds { return }
        livenessTimer?.invalidate()
        timerSeconds = seconds
        let timer = Timer(timeInterval: seconds, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.rescan() }
        }
        RunLoop.main.add(timer, forMode: .common)
        livenessTimer = timer
    }

    public func stop() {
        generation += 1
        pending = false
        livenessTimer?.invalidate()
        livenessTimer = nil
        debounce?.cancel()
        watcher?.stop()
        watcher = nil
        if let revealObserver {
            NotificationCenter.default.removeObserver(revealObserver)
            self.revealObserver = nil
        }
    }

    private func watchDirectory() {
        guard FileManager.default.fileExists(atPath: directory.path) else { return }
        watcher = try? RightKitWatcher(RightKitWatchConfiguration(paths: [directory.path]), queue: .main) {
            [weak self] _ in
            MainActor.assumeIsolated { self?.scheduleRescan() }
        }
    }

    private func scheduleRescan() {
        debounce?.cancel()
        let work = DispatchWorkItem { [weak self] in
            MainActor.assumeIsolated { self?.rescan(remembering: true) }
        }
        debounce = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.12, execute: work)
    }

    private var reading = false
    private var pending = false
    private var generation = 0

    private func rescan(remembering: Bool = false) {
        guard !reading else {
            if remembering { pending = true }
            return
        }
        reading = true
        let issued = generation
        let directory = directory, transcripts = transcripts
        let ignoring = ignoredPIDs()
        let ignoringDirectories = ignoredWorkingDirectories
        let ownership = ownership?.snapshot()
        let labels = self.labels()
        readQueue.async { [weak self] in
            let read = Self.read(directory: directory, labels: labels, transcripts: transcripts,
                                 ignoring: ignoring,
                                 ignoringDirectories: ignoringDirectories,
                                 ownership: ownership)
            let registered = ((try? FileManager.default.contentsOfDirectory(atPath: directory.path)) ?? [])
                .contains { $0.hasSuffix(".json") }
            DispatchQueue.main.async {
                MainActor.assumeIsolated { self?.apply(read, issued: issued, registered: registered) }
            }
        }
    }

    private func apply(_ found: [RightKitAgentSession], issued: Int, registered: Bool = true) {
        reading = false
        defer {
            if pending {
                pending = false
                rescan()
            }
        }
        guard issued == generation else { return }
        if found.isEmpty, !registered, ownership == nil, watcher != nil {
            livenessTimer?.invalidate()
            livenessTimer = nil
        } else {
            startLivenessTimer(active: found.contains { $0.state == .busy || $0.state == .waiting })
        }
        guard found != sessions else { return }
        let summary = found.map { "\($0.name)=\($0.state)" }.joined(separator: " ")
        report(directory, summary)
        sessions = found
    }

    public nonisolated static func read(directory: URL,
                                        labels: RightKitClaudeSurfaceLabels,
                                        transcripts: RightKitClaudeTranscriptReader? = nil,
                                        ignoring: Set<Int32> = [],
                                        ignoringDirectories: Set<String> = [],
                                        ownership: RightKitClaudeSessionOwnership? = nil) -> [RightKitAgentSession] {
        let sources = ownership?.directories ?? [directory]

        var live: [RightKitClaudeSessionRecord] = []
        var origin: [Int32: URL] = [:]

        for source in sources {
            for record in records(in: source, labels: labels, ignoring: ignoring,
                                  ignoringDirectories: ignoringDirectories) {
                if let ownership, !ownership.claims(record, foundIn: source) { continue }
                live.append(record)
                origin[record.pid] = source
            }
        }

        return deduplicated(live)
            .map { record in
                let reader = origin[record.pid].flatMap { ownership?.reader(for: $0) }
                    ?? transcripts
                return state(of: record, transcripts: reader)
            }
            .sorted { $0.since == $1.since ? $0.id < $1.id : $0.since > $1.since }
    }

    public nonisolated static func records(in directory: URL,
                                           labels: RightKitClaudeSurfaceLabels,
                                           ignoring: Set<Int32> = [],
                                           ignoringDirectories: Set<String> = []) -> [RightKitClaudeSessionRecord] {
        let ignoredDirectories = Set(ignoringDirectories.map {
            URL(fileURLWithPath: $0).standardizedFileURL.path
        })
        let names = (try? FileManager.default.contentsOfDirectory(atPath: directory.path)) ?? []
        return names
            .filter { $0.hasSuffix(".json") }
            .compactMap { name -> RightKitClaudeSessionRecord? in
                let url = directory.appendingPathComponent(name)
                guard let data = try? Data(contentsOf: url),
                      let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                      let record = RightKitClaudeSessionRecord(json: json, labels: labels),
                      !ignoring.contains(record.pid),
                      !ignoredDirectories.contains(URL(fileURLWithPath: record.cwd).standardizedFileURL.path),
                      RightKitProcesses.isVerifiedAlive(pid: record.pid, startedAt: record.startedAt, workingDirectory: record.cwd)
                else { return nil }
                return record
            }
    }

    public nonisolated static func state(of record: RightKitClaudeSessionRecord,
                                         transcripts: RightKitClaudeTranscriptReader?) -> RightKitAgentSession {
        guard !record.reportsStatus,
              let sessionID = record.sessionID,
              let activity = transcripts?.activity(sessionID: sessionID, cwd: record.cwd)
        else { return record.session }
        return record.session(state: activity.turn == .inFlight ? .busy : .idle,
                              since: activity.since)
    }

    public nonisolated static func deduplicated(_ records: [RightKitClaudeSessionRecord]) -> [RightKitClaudeSessionRecord] {
        var newest: [String: RightKitClaudeSessionRecord] = [:]
        var unidentified: [RightKitClaudeSessionRecord] = []
        for record in records {
            guard let id = record.sessionID else { unidentified.append(record); continue }
            let candidate = record.startedAt ?? .distantPast
            if let held = newest[id], (held.startedAt ?? .distantPast) >= candidate { continue }
            newest[id] = record
        }
        return Array(newest.values) + unidentified
    }
}
#endif
