#if os(macOS)
import AppKit

/// Keeps one window app running on top of a ``RightKitSupervisedChild``: a copy somebody else started
/// counts as running, copies left by an earlier launch are retired once, and the next child's arguments
/// are held until it is spawned.
@MainActor
public final class RightKitWindowAppSupervisor {
    private let child: RightKitSupervisedChild
    private let bundleIdentifier: String
    private let embedded: URL
    private let executableSuffix: String
    private let backgroundArguments: [String]
    private let retiredCopies: @MainActor (_ retired: Int, _ forced: Int) -> Void
    private var retiredEarlier = false

    /// What the next child is started with.
    public private(set) var arguments: [String]
    public private(set) var activates = false

    /// `embedded` is the app inside the host's bundle and `executableSuffix` its executable's path below
    /// the host's `Contents`, ending in `executableName` under the app's `Contents/MacOS`. Sets the child's
    /// `resolveExecutable`, `externalRunning` and `canStart`.
    public init(
        child: RightKitSupervisedChild, bundleIdentifier: String, embedded: URL, executableName: String,
        executableSuffix: String, backgroundArguments: [String],
        retiredCopies: @escaping @MainActor (_ retired: Int, _ forced: Int) -> Void
    ) {
        self.child = child
        self.bundleIdentifier = bundleIdentifier
        self.embedded = embedded
        self.executableSuffix = executableSuffix
        self.backgroundArguments = backgroundArguments
        self.retiredCopies = retiredCopies
        arguments = backgroundArguments
        child.resolveExecutable = { [weak self] in
            self?.location?.appendingPathComponent("Contents/MacOS/\(executableName)")
        }
        child.externalRunning = { [weak self] in self?.externalRunning ?? false }
        child.canStart = { [weak self] in
            guard let self else { return false }
            self.retireEarlierCopies()
            return !self.externalRunning
        }
    }

    public var location: URL? {
        if FileManager.default.fileExists(atPath: embedded.path) { return embedded }
        return NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundleIdentifier)
    }

    public var externalRunning: Bool {
        !NSRunningApplication.runningApplications(withBundleIdentifier: bundleIdentifier).isEmpty
    }

    public var isRunning: Bool { child.isRunning || externalRunning }

    public func retireEarlierCopies() {
        guard !retiredEarlier else { return }
        retiredEarlier = true
        let outcome = RightKitProcesses.retireEarlier(
            executableSuffix: executableSuffix, sparing: child.processIdentifier)
        retiredCopies(outcome.retired, outcome.forced)
    }

    /// Posts the Darwin notification `show` to a running copy, or starts one with `arguments`. False when
    /// there is no app to start.
    public func open(show: String, arguments: [String], activates: Bool = true) -> Bool {
        retireEarlierCopies()
        if isRunning {
            RightKitDarwinNotify.post(show)
            return true
        }
        guard location != nil else { return false }
        self.arguments = arguments
        self.activates = activates
        child.start()
        return true
    }

    public func launchInBackground() {
        retireEarlierCopies()
        guard !isRunning else { return }
        child.start(ignoringBackoff: false)
    }

    /// The child took ``arguments``; a later one starts in the background.
    public func spawned() {
        arguments = backgroundArguments
        activates = false
    }

    /// Opens the app through the system when it could not be spawned, with `extra` arguments.
    public func openThroughSystem(extra: [String]) {
        guard let url = location else { return }
        let configuration = NSWorkspace.OpenConfiguration()
        configuration.arguments = arguments + extra
        configuration.activates = activates
        NSWorkspace.shared.openApplication(at: url, configuration: configuration)
        spawned()
    }

    public func terminate() {
        child.terminateEveryCopy(executableSuffix: executableSuffix, bundleIdentifier: bundleIdentifier)
    }
}
#endif
