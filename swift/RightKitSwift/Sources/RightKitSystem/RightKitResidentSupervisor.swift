import Foundation

#if os(macOS)
import Darwin

/// What the supervisor did, for the host's log. Delivered on whichever thread did it.
public enum RightKitResidentEvent: Sendable {
    case started
    case startFailed(String)
    case exited(pid: pid_t, uptimeSeconds: Int, requested: Bool)
    case claimTaken(pid: pid_t, uptimeSeconds: Int)
    case crashed(pid: pid_t, uptimeSeconds: Int)
    case exhausted(retryInSeconds: Int)
    case staleStopped(pid: pid_t)
    case adopted(pid: pid_t)
    /// `holder` is nil when the holder could not be identified.
    case claimHeld(holder: (label: String, pid: pid_t)?, retryInSeconds: Int)
    case adoptedStopped
    case stopped
    case restartRequested(running: Bool)
    case adoptedExited
    case watchdogStart
    case stopKilled(pid: pid_t, graceSeconds: Int)
}

public enum RightKitResidentFailure: Equatable, Sendable {
    case start(String)
    case exhausted(restarts: Int, nextTry: Date)
}

public enum RightKitResidentState: Equatable, Sendable {
    case failed(RightKitResidentFailure)
    case paused(seconds: Int)
    case stalled
    case running
    case idle

    /// The state as a host publishes it to other processes, which read these words.
    public var published: String {
        switch self {
        case .failed(.start(let reason)): "failed: \(reason)"
        case .failed(.exhausted(let restarts, let nextTry)): "failed: the engine did not stay running after \(restarts) starts, next try in \(RightKitExhaustedRetry.wait(until: nextTry))"
        case .paused(let seconds): "paused: engine paused after crashes, retrying in \(seconds) s"
        case .stalled: "stalled: the engine is not answering"
        case .running: "running"
        case .idle: "not-registered"
        }
    }
}

/// Keeps one resident engine running as this process's child. The engine holds a claim: when it
/// exits saying the claim is taken, a holder running the same executable is adopted (or stopped
/// when it predates the installed build), and any other holder is waited for. The child is handed
/// an open standard input, so it can end with this process.
@MainActor
public final class RightKitResidentSupervisor {
    public struct Configuration: Sendable {
        public var executable: URL
        public var arguments: [String]
        public var environment: [String: String]
        public var stateDirectory: URL
        public var residentRecord = "resident.json"
        public var holderRecord = "hub-services.json"
        public var holderRole = "hub"
        public var latchRecord = "engine-latch.json"
        public var stopRecord = "engine-stop-requested.json"
        public var maxRestarts = 5
        public var exhaustedRetryDelay: TimeInterval = 120
        public var restartDelay: TimeInterval = 10
        public var stableAfter: TimeInterval = 60
        public var stopGrace: TimeInterval = 15
        public var claimTakenExit: Int32 = 75
        public var claimRetryDelay: TimeInterval = 30
        public var restartClaimRetry: TimeInterval = 2
        public var restartClaimWindow: TimeInterval = 60
        public var heartbeatGrace: TimeInterval = 60
        public var tick: TimeInterval = 5

        public init(executable: URL, arguments: [String], environment: [String: String], stateDirectory: URL) {
            self.executable = executable
            self.arguments = arguments
            self.environment = environment
            self.stateDirectory = stateDirectory
        }

        func record(_ name: String) -> URL { stateDirectory.appendingPathComponent(name) }
    }

    private struct ClaimHolder: Sendable {
        let pid: pid_t
        let label: String
        let start: String?
        let ours: Bool
        let stale: Bool
    }

    public let configuration: Configuration
    /// Whether this process may start the engine at all (for example a fixed install).
    public var canRun: @MainActor () -> Bool = { true }
    public var onEvent: @Sendable (RightKitResidentEvent) -> Void = { _ in }
    /// Called when `state` may have changed.
    public var onChange: (@MainActor () -> Void)?
    /// The engine started holding a request (once until it recovers).
    public var onStalled: (@MainActor (Int) -> Void)?
    /// The engine entered a crash pause.
    public var onPaused: (@MainActor (Int) -> Void)?

    public private(set) var isEnabled = false
    private var timer: Timer?
    private var lastState: RightKitResidentState?
    private var failure: RightKitResidentFailure?
    private var running = false
    private var child: Process?
    private var childStdin: Pipe?
    private var quitting = false
    private var restarts = 0
    private var exhaustedRetries = 0
    /// The program file's change date when the quick retries ran out.
    private var gaveUpProgram: Date?
    private var childStartedAt = Date.distantPast
    private var restartTimer: Timer?
    private var restarting = false
    private var stoppedOnPurpose = false
    private var restartRequestedAt: Date?
    private var adopted: (pid: pid_t, start: String)?
    private var claimHeldByOther = false
    private var resolvingClaim = false
    private var heartbeatFresh = false
    private var pausedSeconds: Int?
    private var stalledSeconds: Int?
    private var stallNoted = false

    public init(_ configuration: Configuration) { self.configuration = configuration }

    public var isInstalled: Bool {
        FileManager.default.isExecutableFile(atPath: configuration.executable.path)
    }

    public var state: RightKitResidentState {
        if let failure { return .failed(failure) }
        if let pausedSeconds { return .paused(seconds: pausedSeconds) }
        if stalledSeconds != nil { return .stalled }
        return running ? .running : .idle
    }

    public var isHealthy: Bool {
        guard running, failure == nil, isEnabled, !engineStalled, stalledSeconds == nil else { return false }
        return child?.isRunning == true || adopted != nil
    }

    private var engineStalled: Bool {
        if pausedSeconds != nil { return true }
        guard child?.isRunning == true || adopted != nil else { return false }
        return !heartbeatFresh && Date().timeIntervalSince(childStartedAt) > configuration.heartbeatGrace
    }

    public var isStarting: Bool {
        guard failure == nil, !engineStalled, isEnabled else { return false }
        return child?.isRunning == true || adopted != nil || resolvingClaim
            || (restartTimer != nil && !claimHeldByOther)
    }

    public var isExpected: Bool { isInstalled && canRun() && isEnabled }

    public nonisolated static func startToken(_ pid: pid_t) -> String? {
        var info = proc_bsdinfo()
        let size = Int32(MemoryLayout<proc_bsdinfo>.size)
        guard proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, &info, size) == size else { return nil }
        return "\(info.pbi_start_tvsec):\(info.pbi_start_tvusec)"
    }

    private func publish() {
        let now = state
        guard now != lastState else { return }
        lastState = now
        onChange?()
    }

    public func setEnabled(_ enabled: Bool) {
        isEnabled = enabled
        if enabled {
            forgetGivingUp()
            restarts = 0
            failure = nil
            claimHeldByOther = false
            stoppedOnPurpose = false
            startChild()
        } else {
            stopChild()
        }
        if enabled, timer == nil {
            let t = Timer(timeInterval: configuration.tick, repeats: true) { [weak self] _ in
                Task { @MainActor in self?.refresh() }
            }
            t.tolerance = 2
            RunLoop.main.add(t, forMode: .common)
            timer = t
        } else if !enabled {
            timer?.invalidate()
            timer = nil
        }
        refresh()
    }

    private func startChild() {
        guard !quitting, isEnabled else { return }
        restartTimer?.invalidate()
        restartTimer = nil
        if child?.isRunning == true || adopted != nil { running = true; publish(); return }
        guard isInstalled, canRun() else { failure = nil; running = false; publish(); return }
        let process = Process()
        process.executableURL = configuration.executable
        process.arguments = configuration.arguments
        process.environment = configuration.environment
        let stdinPipe = Pipe()
        process.standardInput = stdinPipe
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        let claimTakenExit = configuration.claimTakenExit
        process.terminationHandler = { [weak self] finished in
            let pid = finished.processIdentifier
            let exited = finished.terminationReason == .exit
            let clean = exited && finished.terminationStatus == 0
            let taken = exited && finished.terminationStatus == claimTakenExit
            let gaveUp = exited && finished.terminationStatus == RightKitExhaustedRetry.gaveUpExit
            Task { @MainActor in self?.childExited(pid: pid, clean: clean, taken: taken, gaveUp: gaveUp) }
        }
        do {
            try process.run()
            child = process
            childStdin = stdinPipe
            childStartedAt = Date()
            running = true
            failure = nil
            onEvent(.started)
        } catch {
            child = nil
            childStdin = nil
            running = false
            failure = .start(error.localizedDescription)
            onEvent(.startFailed(error.localizedDescription))
            scheduleStart(after: configuration.claimRetryDelay)
        }
        publish()
    }

    private func childExited(pid: pid_t, clean: Bool, taken: Bool, gaveUp: Bool) {
        guard let process = child, process.processIdentifier == pid else { return }
        child = nil
        childStdin = nil
        running = false
        let requested = clean && RightKitResidentRecords.stopRequested(
            file: configuration.record(configuration.stopRecord), since: childStartedAt)
        let uptime = Int(Date().timeIntervalSince(childStartedAt))
        onEvent(clean ? .exited(pid: pid, uptimeSeconds: uptime, requested: requested)
                : taken ? .claimTaken(pid: pid, uptimeSeconds: uptime)
                : .crashed(pid: pid, uptimeSeconds: uptime))
        guard isEnabled, !quitting else { publish(); return }
        if requested {
            stoppedOnPurpose = true
            publish()
            return
        }
        if taken {
            resolveClaimHolder()
            publish()
            return
        }
        if Date().timeIntervalSince(childStartedAt) >= configuration.stableAfter {
            restarts = 0
            forgetGivingUp()
        }
        restarts += 1
        if gaveUp {
            restarts = configuration.maxRestarts + 1
            exhaustedRetries = RightKitExhaustedRetry.quickRetries
        }
        guard restarts <= configuration.maxRestarts else {
            let delay = RightKitExhaustedRetry.delay(
                afterRetries: exhaustedRetries, base: configuration.exhaustedRetryDelay)
            if exhaustedRetries >= RightKitExhaustedRetry.quickRetries {
                gaveUpProgram = programDate()
            } else {
                exhaustedRetries += 1
            }
            failure = .exhausted(restarts: configuration.maxRestarts, nextTry: Date().addingTimeInterval(delay))
            onEvent(.exhausted(retryInSeconds: Int(delay)))
            scheduleStart(after: delay)
            publish()
            return
        }
        scheduleStart(after: configuration.restartDelay)
        publish()
    }

    private func forgetGivingUp() {
        exhaustedRetries = 0
        gaveUpProgram = nil
    }

    private func programDate() -> Date? {
        let path = configuration.executable.resolvingSymlinksInPath().path
        return (try? FileManager.default.attributesOfItem(atPath: path))?[.modificationDate] as? Date
    }

    private func scheduleStart(after delay: TimeInterval) {
        restartTimer?.invalidate()
        let t = Timer(timeInterval: delay, repeats: false) { [weak self] _ in
            Task { @MainActor in
                self?.restartTimer = nil
                self?.startChild()
            }
        }
        RunLoop.main.add(t, forMode: .common)
        restartTimer = t
    }

    private nonisolated static func claimHolder(_ configuration: Configuration) -> ClaimHolder? {
        if let holder = RightKitResidentRecords.holderPid(
            file: configuration.record(configuration.holderRecord), role: configuration.holderRole) {
            return ClaimHolder(pid: holder, label: configuration.holderRole, start: startToken(holder),
                               ours: false, stale: false)
        }
        guard let resident = RightKitResidentRecords.resident(
            file: configuration.record(configuration.residentRecord)) else { return nil }
        let pid = resident.pid
        let engine = configuration.executable
        var buffer = [CChar](repeating: 0, count: 4096)
        let path = proc_pidpath(pid, &buffer, UInt32(buffer.count)) > 0 ? String(cString: buffer) : nil
        let ours = path.map {
            URL(fileURLWithPath: $0).resolvingSymlinksInPath().path == engine.resolvingSymlinksInPath().path
        } ?? false
        var stale = false
        if ours, let token = startToken(pid),
           let started = token.split(separator: ":").first.flatMap({ TimeInterval($0) }),
           let written = (try? FileManager.default.attributesOfItem(atPath: engine.resolvingSymlinksInPath().path))?[.modificationDate] as? Date {
            stale = started.rounded(.down) < written.timeIntervalSince1970.rounded(.down)
        }
        return ClaimHolder(pid: pid, label: resident.service, start: startToken(pid), ours: ours, stale: stale)
    }

    private func resolveClaimHolder() {
        resolvingClaim = true
        let configuration = configuration
        Task.detached(priority: .utility) { [weak self] in
            let holder = Self.claimHolder(configuration)
            await self?.applyClaimHolder(holder)
        }
    }

    private func applyClaimHolder(_ holder: ClaimHolder?) {
        resolvingClaim = false
        guard isEnabled, !quitting, child == nil, adopted == nil else { publish(); return }
        if let holder, holder.ours, holder.stale {
            onEvent(.staleStopped(pid: holder.pid))
            stopDetached([(holder.pid, holder.start)])
            scheduleStart(after: configuration.restartDelay)
        } else if let holder, holder.ours, let start = holder.start {
            adopted = (pid: holder.pid, start: start)
            childStartedAt = Date()
            claimHeldByOther = false
            running = true
            onEvent(.adopted(pid: holder.pid))
        } else {
            claimHeldByOther = holder.map { !$0.ours } ?? false
            let justRestarted = restartRequestedAt.map {
                Date().timeIntervalSince($0) < configuration.restartClaimWindow
            } ?? false
            let delay = (justRestarted && !claimHeldByOther)
                ? configuration.restartClaimRetry : configuration.claimRetryDelay
            onEvent(.claimHeld(holder: holder.map { ($0.label, $0.pid) }, retryInSeconds: Int(delay)))
            scheduleStart(after: delay)
        }
        publish()
    }

    private func adoptedAlive(_ engine: (pid: pid_t, start: String)) -> Bool {
        Self.startToken(engine.pid) == engine.start
    }

    private func stopDetached(_ engines: [(pid: pid_t, start: String?)]) {
        let grace = configuration.stopGrace
        let report = onEvent
        Task.detached(priority: .utility) {
            for engine in engines { Self.stopEngine(engine.pid, start: engine.start, grace: grace, report: report) }
        }
    }

    private func stopChild() {
        restartTimer?.invalidate()
        restartTimer = nil
        claimHeldByOther = false
        if let engine = adopted {
            adopted = nil
            running = false
            if adoptedAlive(engine) {
                onEvent(.adoptedStopped)
                stopDetached([(engine.pid, engine.start)])
            }
        }
        guard let process = child else { return }
        child = nil
        childStdin = nil
        running = false
        guard process.isRunning else { return }
        let pid = process.processIdentifier
        onEvent(.stopped)
        stopDetached([(pid, Self.startToken(pid))])
    }

    public func restart() {
        guard isEnabled, !quitting, !restarting else { return }
        restartTimer?.invalidate()
        restartTimer = nil
        forgetGivingUp()
        restarts = 0
        failure = nil
        claimHeldByOther = false
        stoppedOnPurpose = false
        restartRequestedAt = Date()
        var stopping: [(pid: pid_t, start: String?)] = []
        if let engine = adopted {
            adopted = nil
            if adoptedAlive(engine) { stopping.append((engine.pid, engine.start)) }
        }
        if let process = child {
            child = nil
            childStdin = nil
            if process.isRunning {
                stopping.append((process.processIdentifier, Self.startToken(process.processIdentifier)))
            }
        }
        running = false
        onEvent(.restartRequested(running: !stopping.isEmpty))
        guard !stopping.isEmpty else { startChild(); return }
        restarting = true
        publish()
        let ending = stopping
        let grace = configuration.stopGrace
        let report = onEvent
        Task.detached(priority: .utility) { [weak self] in
            for engine in ending { Self.stopEngine(engine.pid, start: engine.start, grace: grace, report: report) }
            await self?.restartStopped()
        }
    }

    private func restartStopped() {
        restarting = false
        startChild()
    }

    /// Signals `pid` only while it is still the process that started at `start`.
    private nonisolated static func stopEngine(
        _ pid: pid_t, start: String?, grace: TimeInterval, report: @Sendable (RightKitResidentEvent) -> Void
    ) {
        guard let start, startToken(pid) == start else { return }
        kill(pid, SIGTERM)
        let deadline = Date().addingTimeInterval(grace)
        while Date() < deadline, kill(pid, 0) == 0, startToken(pid) == start { Thread.sleep(forTimeInterval: 0.05) }
        if kill(pid, 0) == 0, startToken(pid) == start {
            report(.stopKilled(pid: pid, graceSeconds: Int(grace)))
            kill(pid, SIGKILL)
        }
    }

    /// Stops the engine and waits for it, for application quit.
    public func terminate() {
        quitting = true
        restartTimer?.invalidate()
        restartTimer = nil
        timer?.invalidate()
        timer = nil
        if let engine = adopted {
            adopted = nil
            running = false
            if adoptedAlive(engine) {
                Self.stopEngine(engine.pid, start: engine.start, grace: configuration.stopGrace, report: onEvent)
            }
        }
        guard let process = child else { return }
        child = nil
        childStdin = nil
        running = false
        if process.isRunning {
            Self.stopEngine(process.processIdentifier, start: Self.startToken(process.processIdentifier),
                            grace: configuration.stopGrace, report: onEvent)
        }
    }

    public func refresh() {
        guard isEnabled else { publish(); return }
        // An update while waiting after giving up: one start at once.
        if let known = gaveUpProgram, case .exhausted? = failure, let now = programDate(), now != known {
            gaveUpProgram = now
            startChild()
            return
        }
        if let engine = adopted, !adoptedAlive(engine) {
            adopted = nil
            onEvent(.adoptedExited)
            startChild()
            return
        }
        if child?.isRunning != true, adopted == nil, restartTimer == nil, !resolvingClaim, !restarting,
           !stoppedOnPurpose, !quitting, isInstalled, canRun() {
            onEvent(.watchdogStart)
            startChild()
        }
        running = child?.isRunning == true || adopted != nil
        readRecords()
        publish()
    }

    private func readRecords() {
        let resident = configuration.record(configuration.residentRecord)
        let latch = configuration.record(configuration.latchRecord)
        let supervisorPid = child?.processIdentifier
        Task.detached(priority: .utility) { [weak self] in
            let beating = RightKitResidentRecords.heartbeatIsFresh(file: resident)
            let paused = RightKitResidentRecords.pauseSeconds(file: latch, supervisorPid: supervisorPid)
            let stalled = beating ? RightKitResidentRecords.stallSeconds(file: resident) : nil
            await self?.apply(beating: beating, paused: paused, stalled: stalled)
        }
    }

    private func apply(beating: Bool, paused: Int?, stalled: Int?) {
        let stallChanged = (stalled != nil) != (stalledSeconds != nil)
        stalledSeconds = stalled
        if stallChanged {
            if let stalled {
                if !stallNoted {
                    stallNoted = true
                    onStalled?(stalled)
                }
            } else {
                stallNoted = false
            }
        }
        guard heartbeatFresh != beating || pausedSeconds != paused || stallChanged else { return }
        if pausedSeconds == nil, let paused { onPaused?(paused) }
        heartbeatFresh = beating
        pausedSeconds = paused
        publish()
    }
}
#endif
