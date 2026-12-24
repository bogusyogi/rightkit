#if os(macOS)
import Foundation

/// Watches a service that a bundled helper runs on the host's behalf: the background engine when it
/// holds it, else the host's window app. It also retires copies an earlier launch left running.
@MainActor
public final class RightKitHostedServiceWatch {
    public struct Configuration {
        /// The service's name in the `state` of the two records.
        public var name: String
        /// The helper's path inside the app bundle.
        public var executableSuffix: String
        /// The first argument of the helper's resident copy.
        public var residentArgument: String
        /// How long after supervision starts a missing engine still reads as starting.
        public var engineGrace: TimeInterval
        public var engineRecord: @MainActor () -> URL
        public var appRecord: @MainActor () -> URL
        /// The role the window app's record names.
        public var appRole: String
        public var engineWanted: @MainActor () -> Bool
        public var engineHealthy: @MainActor () -> Bool
        public var engineStarting: @MainActor () -> Bool
        public var retired: @MainActor (_ retired: Int, _ forced: Int) -> Void

        public init(
            name: String, executableSuffix: String, residentArgument: String, engineGrace: TimeInterval = 20,
            engineRecord: @escaping @MainActor () -> URL, appRecord: @escaping @MainActor () -> URL, appRole: String,
            engineWanted: @escaping @MainActor () -> Bool, engineHealthy: @escaping @MainActor () -> Bool,
            engineStarting: @escaping @MainActor () -> Bool,
            retired: @escaping @MainActor (_ retired: Int, _ forced: Int) -> Void
        ) {
            self.name = name
            self.executableSuffix = executableSuffix
            self.residentArgument = residentArgument
            self.engineGrace = engineGrace
            self.engineRecord = engineRecord
            self.appRecord = appRecord
            self.appRole = appRole
            self.engineWanted = engineWanted
            self.engineHealthy = engineHealthy
            self.engineStarting = engineStarting
            self.retired = retired
        }
    }

    private let configuration: Configuration
    private let loop = RightKitPollLoop(every: 5, tolerance: 1, mode: .common)
    private var lastStatus = ""
    private var reaped = false
    private var supervisedAt = Date.distantPast
    private var enginePublished: String?
    private var appPublished: String?

    /// Called when ``status`` changes.
    public var onChange: (() -> Void)?

    public init(_ configuration: Configuration) {
        self.configuration = configuration
    }

    public var binary: URL? {
        let url = Bundle.main.bundleURL.appendingPathComponent(configuration.executableSuffix)
        return FileManager.default.isExecutableFile(atPath: url.path) ? url : nil
    }

    public var engineOwns: Bool {
        enginePublished != nil || (configuration.engineWanted() && configuration.engineHealthy())
    }

    /// The words a host publishes for the service.
    public var status: String {
        if binary == nil { return "not installed" }
        if engineOwns { return enginePublished.flatMap { $0.isEmpty ? nil : $0 } ?? "engine" }
        if let app = appPublished { return app.isEmpty ? "hub running services" : app }
        if configuration.engineStarting() || Date() < supervisedAt.addingTimeInterval(configuration.engineGrace) {
            return "engine starting"
        }
        return "engine down"
    }

    private func publish() {
        let now = status
        guard now != lastStatus else { return }
        lastStatus = now
        onChange?()
    }

    public func supervise() {
        guard !loop.isRunning else { return }
        supervisedAt = Date()
        enginePublished = RightKitResidentRecords.heartbeatIsFresh(file: configuration.engineRecord()) ? "" : nil
        retireFromEarlierLaunches()
        publish()
        loop.start { [weak self] in
            self?.refreshPublished()
            self?.publish()
        }
    }

    public func stop() { loop.stop() }

    private func refreshPublished() {
        loop.run { [weak self] in
            guard let self else { return }
            let name = configuration.name, role = configuration.appRole
            let record = configuration.engineRecord(), appRecord = configuration.appRecord()
            let (engine, app) = await Task.detached(priority: .utility) {
                (RightKitResidentRecords.published(name, file: record),
                 RightKitResidentRecords.published(name, file: appRecord, role: role))
            }.value
            enginePublished = engine
            appPublished = app
            publish()
        }
    }

    /// A resident copy the running engine did not start is left from an earlier launch.
    private func retireFromEarlierLaunches() {
        guard !reaped else { return }
        reaped = true
        let engine = RightKitResidentRecords.holderPid(file: configuration.engineRecord(), role: nil)
        let argument = configuration.residentArgument
        let outcome = RightKitProcesses.retireEarlier(
            executableSuffix: configuration.executableSuffix, sparing: nil
        ) {
            $0.parentPID != engine && RightKitProcesses.firstArgument(of: $0.pid) == argument
        }
        guard outcome.retired > 0 else { return }
        configuration.retired(outcome.retired, outcome.forced)
    }
}
#endif
