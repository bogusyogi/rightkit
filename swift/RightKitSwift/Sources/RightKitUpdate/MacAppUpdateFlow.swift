#if os(macOS)
import Combine
import Foundation
import RightKitHTTP

/// A release as the flow caches it in user defaults.
public struct MacUpdateRelease: Codable, Equatable, Sendable {
    public struct Asset: Codable, Equatable, Sendable {
        public let name: String
        public let url: URL
        public let size: Int64
        public let sha256: String?

        public init(name: String, url: URL, size: Int64, sha256: String?) {
            self.name = name
            self.url = url
            self.size = size
            self.sha256 = sha256
        }
    }

    public let tag: String
    public let notes: String
    public let page: URL?
    public let asset: Asset?

    public init(tag: String, notes: String, page: URL?, asset: Asset?) {
        self.tag = tag
        self.notes = notes
        self.page = page
        self.asset = asset
    }

    public var version: String {
        tag.hasPrefix("v") ? String(tag.dropFirst()) : tag
    }
}

public enum MacUpdateFetch: Sendable {
    case fresh(MacUpdateRelease, etag: String?)
    case unchanged
}

/// Why an asset was not fetched at all.
public enum MacUpdateDownloadError: Error, Equatable, Sendable {
    /// The release states no checksum for it.
    case noChecksum
}

extension MacUpdateRelease {
    /// The update feed a build names: only an HTTPS address counts.
    public static func feedEndpoint(_ text: String?) -> URL? {
        guard let text, let url = URL(string: text), url.scheme == "https" else { return nil }
        return url
    }
}

extension MacUpdateRelease.Asset {
    /// Fetches the asset into `directory`, held to its size and checksum. Throws
    /// ``MacUpdateDownloadError/noChecksum`` or the client's `HTTPError`.
    public func download(
        into directory: URL, using client: HTTPClient, progress: @escaping @Sendable (Double?) -> Void
    ) async throws -> URL {
        guard let sha256 else { throw MacUpdateDownloadError.noChecksum }
        return try await client.download(
            HTTPRequest(url: url, headers: ["Accept": "application/octet-stream"], timeout: 60),
            to: directory.appendingPathComponent(name),
            expectedSize: size, expectedSHA256: sha256, progress: progress).fileURL
    }
}

/// The card the flow asks the host to show.
public struct MacUpdatePrompt: Equatable, Sendable {
    public enum Phase: Equatable, Sendable {
        case available
        case downloading(Double?)
        case extracting(Double)
        case installing
        case restart

        /// One bar over the whole install: the download up to 85%, the unpacking the next 10%. Nil when nothing runs.
        public var progress: Double? {
            switch self {
            case .available, .restart: nil
            case .downloading(let share): (share ?? 0) * 0.85
            case .extracting(let share): 0.85 + min(max(share, 0), 1) * 0.1
            case .installing: 1
            }
        }

        /// True while the install runs: no longer on offer and not yet waiting for a restart.
        public var isInstalling: Bool { self != .available && self != .restart }

        /// What the card offers, in order.
        public var choices: [MacUpdateChoice] {
            switch self {
            case .available: [.install, .later]
            case .restart: [.restart]
            case .downloading, .extracting, .installing: []
            }
        }

        /// The choice a close button makes; nil while the card cannot be closed.
        public var closeChoice: MacUpdateChoice? { isInstalling ? nil : .close }
    }

    public var version: String
    public var notes: String
    public var phase: Phase

    public init(version: String, notes: String, phase: Phase) {
        self.version = version
        self.notes = notes
        self.phase = phase
    }
}

public enum MacUpdateChoice: Sendable {
    case install, later, close, restart
}

/// Why the flow refused on its own; the host words it.
public enum MacUpdateRefusal: Sendable {
    case noInstaller(version: String)
    case updateNeedsInstalledCopy
    case restoreNeedsInstalledCopy
}

/// A Developer ID app's own updater: checks on a schedule, offers a newer release once, downloads,
/// verifies and swaps it in, restores the previous copy, and offers a restart when the installed
/// copy changed underneath. The host supplies the feed, the verified swap and all wording.
@MainActor
public final class MacAppUpdateFlow: ObservableObject {
    public enum Status: Equatable, Sendable {
        case idle
        case checking
        case upToDate
        case available(String)
        case downloading(Double?)
        case installing
        case failed(String)
    }

    public struct Host {
        public var currentVersion: String
        /// `<short version>+<build>` of the running app.
        public var runningBuildKey: String
        public var installLocation: URL
        public var isFixedInstall: @MainActor () -> Bool
        public var checksAutomatically: @MainActor () -> Bool
        public var fetch: @Sendable (_ etag: String?) async throws -> MacUpdateFetch
        public var download: @Sendable (
            _ asset: MacUpdateRelease.Asset, _ directory: URL,
            _ progress: @escaping @Sendable (Double?) -> Void
        ) async throws -> URL
        public var makeWorkDirectory: @Sendable () throws -> URL
        /// Copies the app out of the downloaded image and verifies it.
        public var stage: @Sendable (_ image: URL, _ work: URL, _ version: String, _ current: String) throws -> URL
        /// Verifies the staged copy again and swaps it into place.
        public var replace: @Sendable (_ staged: URL, _ version: String) throws -> Void
        public var stagePrevious: @Sendable (_ work: URL) throws -> URL
        /// Swaps `staged` in when given, then starts the helper that reopens the app.
        public var spawnRelaunch: @Sendable (_ staged: URL?, _ work: URL?) throws -> Void
        public var finishPendingSwap: @Sendable (_ runningBuild: String) -> Void
        public var installedBuildKey: @MainActor () -> String?
        public var terminate: @MainActor () -> Void
        public var summary: @MainActor (String) -> String
        public var words: @MainActor (MacUpdateRefusal) -> String
        public var installFailed: @MainActor (String) async -> Void

        public init(
            currentVersion: String, runningBuildKey: String, installLocation: URL,
            isFixedInstall: @escaping @MainActor () -> Bool,
            checksAutomatically: @escaping @MainActor () -> Bool,
            fetch: @escaping @Sendable (String?) async throws -> MacUpdateFetch,
            download: @escaping @Sendable (MacUpdateRelease.Asset, URL, @escaping @Sendable (Double?) -> Void) async throws -> URL,
            makeWorkDirectory: @escaping @Sendable () throws -> URL,
            stage: @escaping @Sendable (URL, URL, String, String) throws -> URL,
            replace: @escaping @Sendable (URL, String) throws -> Void,
            stagePrevious: @escaping @Sendable (URL) throws -> URL,
            spawnRelaunch: @escaping @Sendable (URL?, URL?) throws -> Void,
            finishPendingSwap: @escaping @Sendable (String) -> Void,
            installedBuildKey: @escaping @MainActor () -> String?,
            terminate: @escaping @MainActor () -> Void,
            summary: @escaping @MainActor (String) -> String,
            words: @escaping @MainActor (MacUpdateRefusal) -> String,
            installFailed: @escaping @MainActor (String) async -> Void
        ) {
            self.currentVersion = currentVersion
            self.runningBuildKey = runningBuildKey
            self.installLocation = installLocation
            self.isFixedInstall = isFixedInstall
            self.checksAutomatically = checksAutomatically
            self.fetch = fetch
            self.download = download
            self.makeWorkDirectory = makeWorkDirectory
            self.stage = stage
            self.replace = replace
            self.stagePrevious = stagePrevious
            self.spawnRelaunch = spawnRelaunch
            self.finishPendingSwap = finishPendingSwap
            self.installedBuildKey = installedBuildKey
            self.terminate = terminate
            self.summary = summary
            self.words = words
            self.installFailed = installFailed
        }
    }

    @Published public private(set) var status: Status = .idle
    @Published public private(set) var prompt: MacUpdatePrompt?
    @Published public private(set) var pending: String?
    @Published public private(set) var lastChecked: Date?

    public static let checkInterval: TimeInterval = 6 * 60 * 60
    private static let tickInterval: TimeInterval = 30 * 60

    private enum Keys {
        static let etag = "update.etag"
        static let release = "update.release"
        static let lastAttempt = "update.lastAttempt"
        static let lastChecked = "update.lastChecked"
        static let offered = "update.offeredVersion"
    }

    private let host: Host
    private let defaults: UserDefaults
    private var release: MacUpdateRelease?
    private var checkTask: Task<Void, Never>?
    private var installTask: Task<Void, Never>?
    private var timer: Timer?
    private var stalenessTimer: Timer?
    private var dismissedDiskBuild: String?

    public init(host: Host, defaults: UserDefaults = .standard) {
        self.host = host
        self.defaults = defaults
        if let data = defaults.data(forKey: Keys.release),
           let cached = try? JSONDecoder().decode(MacUpdateRelease.self, from: data) {
            release = cached
        }
        lastChecked = defaults.object(forKey: Keys.lastChecked) as? Date
        if let newer = newerRelease, newer.asset != nil {
            pending = newer.version
            status = .available(newer.version)
        }
    }

    /// Whether to mark that an update waits: one is pending and no prompt is up to say so.
    public var unpromptedPending: AnyPublisher<Bool, Never> {
        $pending.combineLatest($prompt)
            .map { pending, prompt in pending != nil && prompt == nil }
            .removeDuplicates()
            .eraseToAnyPublisher()
    }

    public var currentVersion: String { host.currentVersion }

    /// The state as a JSON object for a settings window in another process.
    public func snapshot(build: String?, previousVersion: String?) -> [String: Any] {
        var state: [String: Any] = [
            "current": currentVersion,
            "build": build ?? NSNull(),
            "available": pending ?? NSNull(),
            "previous": previousVersion ?? NSNull(),
            "lastChecked": lastChecked.map { ISO8601DateFormatter().string(from: $0) } ?? NSNull(),
        ]
        switch status {
        case .idle:
            state["status"] = "idle"
        case .checking:
            state["status"] = "checking"
        case .upToDate:
            state["status"] = "upToDate"
        case .available(let version):
            state["status"] = "available"
            state["available"] = version
        case .downloading(let share):
            state["status"] = "downloading"
            if let share { state["progress"] = share }
        case .installing:
            state["status"] = "installing"
        case .failed(let reason):
            state["status"] = "failed"
            state["message"] = reason
        }
        return state
    }

    public func start() {
        if host.isFixedInstall() {
            let running = host.runningBuildKey
            let finish = host.finishPendingSwap
            Task.detached(priority: .utility) { finish(running) }
        }
        checkIfDue()
        checkInstalledCopy()
        stalenessTimer = Timer.scheduledTimer(withTimeInterval: 60, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.checkInstalledCopy() }
        }
        stalenessTimer?.tolerance = 15
        timer = Timer.scheduledTimer(withTimeInterval: Self.tickInterval, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.checkIfDue() }
        }
        timer?.tolerance = 60
    }

    public func checkNow() {
        check(offering: true)
    }

    private func checkIfDue() {
        guard host.checksAutomatically(), isDue else { return }
        check(offering: false)
    }

    private var isDue: Bool {
        guard let last = defaults.object(forKey: Keys.lastAttempt) as? Date else { return true }
        return Date().timeIntervalSince(last) >= Self.checkInterval
    }

    private var isBusy: Bool {
        switch status {
        case .downloading, .installing: return true
        default: return false
        }
    }

    private func check(offering: Bool) {
        guard checkTask == nil, !isBusy else { return }
        status = .checking
        defaults.set(Date(), forKey: Keys.lastAttempt)
        let unverifiable = release?.asset != nil && release?.asset?.sha256 == nil
        let etag = release == nil || unverifiable ? nil : defaults.string(forKey: Keys.etag)
        let fetch = host.fetch
        checkTask = Task {
            do {
                let result = try await fetch(etag)
                self.received(result, offering: offering)
            } catch {
                self.checkTask = nil
                self.status = .failed(error.localizedDescription)
            }
        }
    }

    private func received(_ result: MacUpdateFetch, offering: Bool) {
        checkTask = nil
        if case .fresh(let latest, let etag) = result {
            release = latest
            if let data = try? JSONEncoder().encode(latest) { defaults.set(data, forKey: Keys.release) }
            if let etag { defaults.set(etag, forKey: Keys.etag) } else { defaults.removeObject(forKey: Keys.etag) }
        }
        let now = Date()
        lastChecked = now
        defaults.set(now, forKey: Keys.lastChecked)
        evaluate(offering: offering)
    }

    private var newerRelease: MacUpdateRelease? {
        guard let release,
              SemanticVersion.isNewer(release.version, than: currentVersion, allowShort: true) else { return nil }
        return release
    }

    private func evaluate(offering: Bool) {
        guard let newer = newerRelease else {
            pending = nil
            status = .upToDate
            return
        }
        guard newer.asset != nil else {
            pending = nil
            status = .failed(host.words(.noInstaller(version: newer.version)))
            return
        }
        pending = newer.version
        status = .available(newer.version)
        if prompt == nil, offering || defaults.string(forKey: Keys.offered) != newer.version {
            prompt = MacUpdatePrompt(version: newer.version, notes: host.summary(newer.notes), phase: .available)
            defaults.set(newer.version, forKey: Keys.offered)
        }
    }

    private var runsInstalledCopy: Bool {
        Bundle.main.bundleURL.resolvingSymlinksInPath().standardizedFileURL.path == host.installLocation.path
    }

    public func install() {
        guard installTask == nil, !isBusy, let newer = newerRelease, let asset = newer.asset else { return }
        guard runsInstalledCopy else {
            prompt = nil
            status = .failed(host.words(.updateNeedsInstalledCopy))
            return
        }
        let version = newer.version
        let current = currentVersion
        prompt = MacUpdatePrompt(version: version, notes: host.summary(newer.notes), phase: .downloading(nil))
        status = .downloading(nil)
        installTask = Task {
            await self.runInstall(asset: asset, version: version, current: current)
        }
    }

    public func restorePrevious() {
        guard installTask == nil, !isBusy else { return }
        guard runsInstalledCopy else {
            status = .failed(host.words(.restoreNeedsInstalledCopy))
            return
        }
        prompt = nil
        status = .installing
        installTask = Task {
            await self.runRestore()
        }
    }

    private func runRestore() async {
        var workDirectory: URL?
        do {
            let work = try host.makeWorkDirectory()
            workDirectory = work
            let stagePrevious = host.stagePrevious
            let spawn = host.spawnRelaunch
            try await Task.detached(priority: .userInitiated) {
                let staged = try stagePrevious(work)
                try spawn(staged, work)
            }.value
            host.terminate()
        } catch {
            if let workDirectory { try? FileManager.default.removeItem(at: workDirectory) }
            installTask = nil
            status = .failed(error.localizedDescription)
        }
    }

    public func respond(_ choice: MacUpdateChoice) {
        switch choice {
        case .install: install()
        case .later, .close:
            if prompt?.phase == .restart { dismissedDiskBuild = host.installedBuildKey() }
            prompt = nil
        case .restart:
            restartIntoInstalledCopy()
        }
    }

    private func checkInstalledCopy() {
        guard Bundle.main.bundleURL.standardizedFileURL.path == host.installLocation.path,
              let onDisk = host.installedBuildKey(), onDisk != host.runningBuildKey,
              onDisk != dismissedDiskBuild else { return }
        if let current = prompt, current.phase != .available, current.phase != .restart { return }
        if prompt?.phase == .restart { return }
        prompt = MacUpdatePrompt(version: onDisk.split(separator: "+").first.map(String.init) ?? currentVersion,
                                 notes: "", phase: .restart)
    }

    private func restartIntoInstalledCopy() {
        do {
            try host.spawnRelaunch(nil, nil)
            host.terminate()
        } catch {
            prompt = nil
            status = .failed(error.localizedDescription)
        }
    }

    private func runInstall(asset: MacUpdateRelease.Asset, version: String, current: String) async {
        var workDirectory: URL?
        do {
            let work = try host.makeWorkDirectory()
            workDirectory = work
            let image = try await host.download(asset, work) { share in
                Task { @MainActor in self.downloadProgressed(share) }
            }

            status = .installing
            setPhase(.extracting(0.5))
            let stage = host.stage
            let staged = try await Task.detached(priority: .userInitiated) {
                try stage(image, work, version, current)
            }.value

            setPhase(.installing)
            let replace = host.replace
            try await Task.detached(priority: .userInitiated) {
                try replace(staged, version)
            }.value

            try host.spawnRelaunch(nil, work)
            host.terminate()
        } catch {
            if let workDirectory { try? FileManager.default.removeItem(at: workDirectory) }
            installTask = nil
            prompt = nil
            status = .failed(error.localizedDescription)
            await host.installFailed(version)
        }
    }

    private func downloadProgressed(_ share: Double?) {
        guard case .downloading = status else { return }
        status = .downloading(share)
        setPhase(.downloading(share))
    }

    private func setPhase(_ phase: MacUpdatePrompt.Phase) {
        guard prompt != nil else { return }
        prompt?.phase = phase
    }
}
#endif
