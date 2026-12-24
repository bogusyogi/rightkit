#if os(macOS)
import Foundation
import RightKitSystem

/// What happened to the hub a ``RightKitHubSupervisor`` keeps, for the host's log and notes.
public enum RightKitHubSupervisorEvent: Equatable, Sendable {
    case retried(latched: Bool)
    /// It kept exiting and is left alone for a while; the person should be told.
    case latched(reason: String, exits: Int, code: Int32)
    case respawnScheduled(exits: Int, code: Int32, delay: Int)
    case latchReleased(cooldown: Int)
    case spawnerRejected(pid: pid_t)
    /// It said starting it again will not help.
    case refusedForGood(code: Int32)
    case handOverFailed
    case retiredCopies(retired: Int, forced: Int)
    /// The chat heartbeat is old, but something else wrote it; the hub is left running.
    case chatBeatByOther(age: Int, writer: pid_t?, hub: pid_t?)
    /// The hub stopped beating and is being restarted.
    case chatStalled(age: Int)
    case engineStalled(seconds: Int)
}

/// A host's hub app, kept running: started with the owner channel's key on its standard input,
/// restarted after crashes and stalls, and opened through the system when it cannot be spawned.
@MainActor
public final class RightKitHubSupervisor {
    /// The arguments the host and its hub agreed on.
    public struct Flags: Sendable {
        public let background: String
        public let ownerPipe: String
        public let engineExpected: String
        /// The hub was spawned by this process.
        public let owned: String
        /// The hub was opened through the system and ends with the host.
        public let tied: String

        public init(background: String, ownerPipe: String, engineExpected: String, owned: String, tied: String) {
            self.background = background
            self.ownerPipe = ownerPipe
            self.engineExpected = engineExpected
            self.owned = owned
            self.tied = tied
        }

        /// What a spawned hub is started with, after `arguments`.
        public func spawn(_ arguments: [String], ownerChannel: Bool, expectsEngine: Bool) -> [String] {
            arguments + (ownerChannel ? [ownerPipe] : []) + (expectsEngine ? [engineExpected] : []) + [owned]
        }
    }

    public struct Configuration {
        public var bundleIdentifier: String
        /// The hub app inside the host's bundle.
        public var embeddedApp: URL
        public var executableName: String
        /// The executable's path below the host's `Contents`.
        public var executableSuffix: String
        public var executable: URL
        public var logsDirectory: URL?
        public var ownerDomain: String
        public var flags: Flags
        public var health: RightKitHubHealth
        /// Why a hub that could not read the person's agreement is not started again.
        public var refusedReason: String
        public var environment: @MainActor () -> [String: String]
        public var expectsEngine: @MainActor () -> Bool

        public init(
            bundleIdentifier: String, embeddedApp: URL, executableName: String, executableSuffix: String,
            executable: URL, logsDirectory: URL?, ownerDomain: String, flags: Flags, health: RightKitHubHealth,
            refusedReason: String, environment: @escaping @MainActor () -> [String: String],
            expectsEngine: @escaping @MainActor () -> Bool
        ) {
            self.bundleIdentifier = bundleIdentifier
            self.embeddedApp = embeddedApp
            self.executableName = executableName
            self.executableSuffix = executableSuffix
            self.executable = executable
            self.logsDirectory = logsDirectory
            self.ownerDomain = ownerDomain
            self.flags = flags
            self.health = health
            self.refusedReason = refusedReason
            self.environment = environment
            self.expectsEngine = expectsEngine
        }
    }

    private var configuration: Configuration
    private let note: @MainActor (RightKitHubSupervisorEvent) -> Void
    private let child: RightKitSupervisedChild
    private var app: RightKitWindowAppSupervisor!
    private var owner: HubOwnerHost

    /// Called when ``status`` may have changed.
    public var onChange: (@MainActor () -> Void)? {
        get { child.onChange }
        set { child.onChange = newValue }
    }

    /// Writes one lifecycle record in the host's own line format.
    public var recorder: (@MainActor (String, [String: Int], URL) -> Void)? {
        get { child.recorder }
        set { child.recorder = newValue }
    }

    public init(_ configuration: Configuration, note: @escaping @MainActor (RightKitHubSupervisorEvent) -> Void) {
        self.configuration = configuration
        self.note = note
        owner = HubOwnerHost(domain: configuration.ownerDomain)
        child = RightKitSupervisedChild(RightKitSupervisedChild.Configuration(
            name: "hub",
            executable: configuration.executable,
            logsDirectory: configuration.logsDirectory,
            policy: RightKitRestartPolicy(latchCooldown: RightKitHubHealth.latchCooldown),
            qualityOfService: .default))
        app = RightKitWindowAppSupervisor(
            child: child, bundleIdentifier: configuration.bundleIdentifier,
            embedded: configuration.embeddedApp, executableName: configuration.executableName,
            executableSuffix: configuration.executableSuffix,
            backgroundArguments: [configuration.flags.background],
            retiredCopies: { note(.retiredCopies(retired: $0, forced: $1)) })
        child.prepareProcess = { [weak self] in self?.prepare($0) }
        child.onSpawned = { [weak self] _ in self?.handOver() }
        child.onExit = { [weak self] process, code, _, planned in
            self?.owner.hubExited(pid: process.processIdentifier)
            if !planned, code == RightKitHubExit.spawnerRejected {
                note(.spawnerRejected(pid: process.processIdentifier))
            }
        }
        child.permanentLatch = { [weak self] code in
            guard code == RightKitHubExit.agreementUnavailable else { return nil }
            note(.refusedForGood(code: code))
            return self?.configuration.refusedReason
        }
        child.onSpawnFailed = { [weak self] in self?.openWithoutOwnerChannel() }
        child.onFailure = { [weak self] outcome, code, exits in self?.failed(outcome, code: code, exits: exits) }
        child.onLatchReleased = { [weak self] in
            let cooldown = Int(RightKitHubHealth.latchCooldown)
            note(.latchReleased(cooldown: cooldown))
            self?.child.record("latch_released", ["cooldown_s": cooldown])
        }
        child.onTick = { [weak self] in
            self?.restartIfChatStalled()
            self?.reportEngineStall()
        }
    }

    /// `running`, `starting`, `restarting`, `latched: <reason>` or `not installed`.
    public var status: String { child.status.text }
    public var isRunning: Bool { app.isRunning }

    public func supervise() { child.supervise() }
    public func retireEarlierCopies() { app.retireEarlierCopies() }
    public func launchInBackground() { app.launchInBackground() }
    public func terminate() { app.terminate() }

    /// Posts `show` to a running hub, or starts one with `arguments`. False when there is no hub to start.
    public func open(show: String, arguments: [String]) -> Bool { app.open(show: show, arguments: arguments) }

    /// Clears a latch and starts the hub now.
    public func retry() {
        let latched = child.latchReason != nil
        note(.retried(latched: latched))
        child.record("retry", ["latched": latched ? 1 : 0])
        child.retry()
    }

    /// The command inside an envelope the running hub signed, or nil when it is forged, replayed or stale.
    public func openOwnerCommand(_ envelope: [String: Any]) -> [String: Any]? { owner.open(envelope) }

    private func prepare(_ process: Process) {
        let input = owner.prepare()
        process.arguments = configuration.flags.spawn(
            app.arguments, ownerChannel: input != nil, expectsEngine: configuration.expectsEngine())
        process.environment = configuration.environment()
        process.standardInput = input ?? FileHandle.nullDevice
    }

    private func handOver() {
        do {
            try owner.handOver(to: child.processIdentifier)
        } catch {
            note(.handOverFailed)
        }
        app.spawned()
    }

    /// Opens the hub through the system; the tests record the call instead of launching an app.
    var openThroughSystem: @MainActor (RightKitWindowAppSupervisor, [String]) -> Void = {
        $0.openThroughSystem(extra: $1)
    }

    private func openWithoutOwnerChannel() {
        owner.abandon()
        openThroughSystem(app, [configuration.flags.tied])
    }

    private func failed(_ outcome: RightKitRestartState.Outcome, code: Int32, exits: Int) {
        switch outcome {
        case .latched(let reason):
            note(.latched(reason: reason, exits: exits, code: code))
            child.record("latch_shown", ["exits_in_window": exits])
        case .respawnScheduled(let delay):
            note(.respawnScheduled(exits: exits, code: code, delay: delay))
        case .alreadyLatched:
            break
        }
    }

    private func restartIfChatStalled() {
        act(on: configuration.health.chatVerdict(hubRunning: app.isRunning))
    }

    func act(on verdict: RightKitHeartbeatWatch.Verdict) {
        switch verdict {
        case .fine:
            break
        case .writtenByOther(let age, let writer, let hub):
            note(.chatBeatByOther(age: age, writer: writer, hub: hub))
        case .stalled(let age, let pid):
            note(.chatStalled(age: age))
            child.stopAsFailure(pid: pid)
        }
    }

    private func reportEngineStall() {
        if let seconds = configuration.health.engineStallToReport() { note(.engineStalled(seconds: seconds)) }
    }
}
#endif
