#if os(macOS)
import AppKit

/// The host's switches, read whenever the flow needs them.
public struct DiskImageInstallSettings: Sendable, Equatable {
    public var enabled: Bool
    /// Install a trusted app that has no installed copy without asking.
    public var installNewWithoutAsking: Bool
    /// Replace an installed copy with a newer trusted one without asking.
    public var updateWithoutAsking: Bool
    public var trashDownload: Bool

    public init(enabled: Bool, installNewWithoutAsking: Bool, updateWithoutAsking: Bool, trashDownload: Bool) {
        self.enabled = enabled
        self.installNewWithoutAsking = installNewWithoutAsking
        self.updateWithoutAsking = updateWithoutAsking
        self.trashDownload = trashDownload
    }
}

/// What the card says now. The host words and draws it.
public enum DiskImageInstallCard {
    public enum Choice: Sendable, Equatable {
        case install
        case replace
        case quitAndUpdate
    }

    public enum Warning: Sendable, Equatable {
        case signatureInvalid
        case notNotarized
        /// The installed app was signed by another developer team.
        case differentPublisher
        case running
    }

    case installer(package: URL)
    case several(mount: URL)
    case unsupported(mount: URL, reason: DiskImageUnsupportedReason)
    case nameTaken(DiskImageApp)
    /// Another developer team signed the image, so the running app is not replaced by it.
    case cannotReplaceItself(DiskImageApp)
    case question(DiskImageApp, choice: Choice, warning: Warning?)
    case alreadyInstalled(DiskImageApp, at: URL, ejected: Bool, downloadTrashed: Bool)
    case working(DiskImageApp, cancellable: Bool)
    case restarting(DiskImageApp)
    case updatedNeedsRestart(DiskImageApp)
    case stillOpen(DiskImageApp)
    case ejectedWhileInstalling(DiskImageApp)
    case installed(DiskImageApp, destination: URL, updated: Bool, ejected: Bool, downloadTrashed: Bool, reopened: Bool)
    case cancelled(DiskImageApp)
    case failed(DiskImageApp, DiskImageFailure)
    case undoing(name: String, iconPath: String)
    /// `restored` is the copy put back; nil when the new copy was only removed.
    case undone(name: String, restored: URL?, iconPath: String)
    case undoFailed(name: String, iconPath: String, stillOpen: Bool)
}

public enum DiskImageInstallChoice: Sendable, Equatable {
    case install
    case replace
    case quitAndUpdate
    case undo
    case openInstalled
    case openInstaller
    case showImage
    case cancel
    case dismiss
}

/// Counted steps of the flow, for the host's diagnostics.
public enum DiskImageInstallEvent: Sendable, Equatable {
    public enum SkipReason: Int, Sendable { case disabled = 1, notOpenedByUser = 2, alreadyReading = 3 }

    case watching
    case stopped
    case skipped(SkipReason)
    case mounted
    case readGaveUp
    /// 0 nothing usable, 1 app, 2 installer, 3 several apps, 4 unsupported.
    case read(kind: Int)
    case app(installed: Int, running: Int, signed: Bool, notarized: Bool, auto: Bool, autoUpdate: Bool)
    case alreadyInstalled
    case installed(succeeded: Bool, ejected: Bool, replacing: Bool)
}

/// What the flow needs from the app that hosts it.
public struct DiskImageInstallHost {
    public var settings: () -> DiskImageInstallSettings
    /// Draws the card, or takes it down for nil. False when it cannot be shown now.
    public var present: (DiskImageInstallCard?) -> Bool
    public var record: (DiskImageInstallEvent) -> Void
    public var arbiterNotice: @Sendable (DiskImageArbiterNotice) -> Void
    public var closeFinderWindows: @Sendable (URL) async -> Void
    /// True while the host is keeping every notice on screen.
    public var holdsNotices: () -> Bool
    /// Replaces the running app with the staged copy once the app quits.
    public var spawnSwap: @Sendable (_ staged: URL, _ workDirectory: URL?) throws -> Void
    public var quitForSwap: () -> Void
    /// True when the copy on disk is already not the one running.
    public var installedCopyChanged: () -> Bool

    public init(settings: @escaping () -> DiskImageInstallSettings,
                present: @escaping (DiskImageInstallCard?) -> Bool,
                record: @escaping (DiskImageInstallEvent) -> Void,
                arbiterNotice: @escaping @Sendable (DiskImageArbiterNotice) -> Void,
                closeFinderWindows: @escaping @Sendable (URL) async -> Void,
                holdsNotices: @escaping () -> Bool,
                spawnSwap: @escaping @Sendable (_ staged: URL, _ workDirectory: URL?) throws -> Void,
                quitForSwap: @escaping () -> Void,
                installedCopyChanged: @escaping () -> Bool) {
        self.settings = settings
        self.present = present
        self.record = record
        self.arbiterNotice = arbiterNotice
        self.closeFinderWindows = closeFinderWindows
        self.holdsNotices = holdsNotices
        self.spawnSwap = spawnSwap
        self.quitForSwap = quitForSwap
        self.installedCopyChanged = installedCopyChanged
    }
}

/// Watches for disk images the user opens and takes each from question to installed, one card at a
/// time, with undo.
@MainActor
public final class DiskImageInstallFlow {
    private let engine: DiskImageEngine
    private let host: DiskImageInstallHost
    private var observers: [NSObjectProtocol] = []

    private var reading = Set<String>()
    private var queue: [DiskImageContents] = []
    private var current: DiskImageContents?

    private var control: DiskImageInstallControl?
    private var jobToken: UUID?
    private var busy = false
    private var cancelOffered = false
    private var ejectedWhileBusy = false

    private var resultUp = false
    private var resultExpires = false
    private var dismissTimer: Timer?
    private var dismissPaused: TimeInterval?
    private var hovering = false
    private var undoable: Installation?
    private var alreadyInstalled: URL?
    private var reopenActivates = false

    private static let resultLife: TimeInterval = 8
    private static let quitPatience: TimeInterval = 10

    private struct Installation {
        let destination: URL
        let bundleID: String?
        let name: String
        let replaced: [DiskImageTrashedCopy]
        let wasRunning: [URL]
    }

    public init(engine: DiskImageEngine, host: DiskImageInstallHost) {
        self.engine = engine
        self.host = host
    }

    public func sync() {
        host.settings().enabled ? start() : stop()
    }

    public func stop() {
        if !observers.isEmpty { host.record(.stopped) }
        let center = NSWorkspace.shared.notificationCenter
        observers.forEach { center.removeObserver($0) }
        observers.removeAll()
        control?.requestCancel()
        queue.removeAll()
        reading.removeAll()
        if current != nil || resultUp { clearCard() }
    }

    private func start() {
        guard observers.isEmpty else { return }
        let center = NSWorkspace.shared.notificationCenter
        observers.append(center.addObserver(forName: NSWorkspace.didMountNotification,
                                            object: nil, queue: .main) { [weak self] note in
            guard let url = note.userInfo?[NSWorkspace.volumeURLUserInfoKey] as? URL else { return }
            Task { @MainActor in self?.mounted(url) }
        })
        observers.append(center.addObserver(forName: NSWorkspace.didUnmountNotification,
                                            object: nil, queue: .main) { [weak self] note in
            guard let url = note.userInfo?[NSWorkspace.volumeURLUserInfoKey] as? URL else { return }
            Task { @MainActor in self?.unmounted(url) }
        })
        host.record(.watching)
    }

    private func mounted(_ url: URL) {
        guard host.settings().enabled else {
            host.record(.skipped(.disabled)); return
        }
        guard Self.openedByUser(url) else {
            host.record(.skipped(.notOpenedByUser)); return
        }
        guard reading.insert(url.path).inserted else {
            host.record(.skipped(.alreadyReading)); return
        }
        host.record(.mounted)
        let engine = engine, closeWindows = host.closeFinderWindows, notice = host.arbiterNotice
        Task.detached(priority: .userInitiated) {
            if engine.holdsInstallable(mountedAt: url) {
                await closeWindows(url)
            }
        }
        Task { [weak self] in
            let appeared = await Task.detached { DiskImageArbiter.waitUntilAppeared(mountedAt: url) { notice($0) } }.value
            var contents: DiskImageContents?
            if appeared {
                contents = await Task.detached { engine.inspect(mountedAt: url) }.value
                if contents == nil { self?.host.record(.readGaveUp) }
            }
            self?.finishedReading(url, contents)
        }
    }

    private static func openedByUser(_ url: URL) -> Bool {
        guard url.standardizedFileURL.path.hasPrefix("/Volumes/") else { return false }
        let values = try? url.resourceValues(forKeys: [.volumeIsBrowsableKey, .isHiddenKey])
        return values?.volumeIsBrowsable == true && values?.isHidden != true
    }

    private func finishedReading(_ url: URL, _ contents: DiskImageContents?) {
        reading.remove(url.path)
        guard host.settings().enabled, let contents else {
            host.record(.read(kind: 0)); return
        }
        let kind: Int
        switch contents {
        case .app: kind = 1
        case .installer: kind = 2
        case .several: kind = 3
        case .unsupported: kind = 4
        }
        host.record(.read(kind: kind))
        guard FileManager.default.fileExists(atPath: contents.mountURL.path) else { return }
        queue.append(contents)
        advance()
    }

    private func unmounted(_ url: URL) {
        queue.removeAll { $0.mountURL.path == url.path }
        guard let current, current.mountURL.path == url.path else { return }
        if busy {
            if jobToken != nil, control?.requestCancel() == true { ejectedWhileBusy = true }
            return
        }
        guard !resultUp else { return }
        clearCard()
    }

    private func advance() {
        guard current == nil, !busy, !queue.isEmpty else { return }
        let next = queue.removeFirst()
        current = next
        switch next {
        case .app(let app):
            handle(app)
        case .installer(_, let pkg):
            ask(.installer(package: pkg))
        case .several(let mount):
            ask(.several(mount: mount))
        case .unsupported(let mount, let reason):
            ask(.unsupported(mount: mount, reason: reason))
        }
    }

    func handle(_ app: DiskImageApp) {
        if app.nameTaken {
            ask(.nameTaken(app))
            return
        }
        if let same = app.copies.first(where: { $0.version.isSameRelease(as: app.version) }) {
            dismissInstalled(app, at: same.url)
            return
        }
        let running = runningCopies(of: app)
        let settings = host.settings()
        host.record(.app(installed: app.copies.count, running: running.count,
                         signed: app.signatureValid, notarized: app.notarized,
                         auto: settings.installNewWithoutAsking, autoUpdate: settings.updateWithoutAsking))
        if app.refusedByRunningApp {
            ask(.cannotReplaceItself(app))
            return
        }
        if app.copies.isEmpty {
            if settings.installNewWithoutAsking, app.trusted, running.isEmpty {
                runInstall(app, replacing: false)
            } else {
                ask(question(app, running: !running.isEmpty))
            }
        } else {
            let installedNewest = app.copies.map(\.version).reduce(app.copies[0].version) {
                $1.isNewer(than: $0) ? $1 : $0
            }
            if settings.updateWithoutAsking, app.trusted, !app.differentPublisher, !app.publisherUnknown,
               app.version.isNewer(than: installedNewest) {
                runInstall(app, replacing: true)
            } else {
                ask(question(app, running: !running.isEmpty))
            }
        }
    }

    private func ask(_ card: DiskImageInstallCard) {
        guard host.present(card) else {
            current = nil
            advance()
            return
        }
        if let mount = current?.mountURL { closeFinderWindows(mount) }
    }

    private func closeFinderWindows(_ mount: URL) {
        let close = host.closeFinderWindows
        Task { await close(mount) }
    }

    private func question(_ app: DiskImageApp, running: Bool) -> DiskImageInstallCard {
        var warning: DiskImageInstallCard.Warning?
        if !app.signatureValid {
            warning = .signatureInvalid
        } else if app.differentPublisher {
            warning = .differentPublisher
        } else if !app.notarized {
            warning = .notNotarized
        } else if running {
            warning = .running
        }
        let choice: DiskImageInstallCard.Choice = running ? .quitAndUpdate
            : (app.copies.isEmpty ? .install : .replace)
        return .question(app, choice: choice, warning: warning)
    }

    private func dismissInstalled(_ app: DiskImageApp, at installed: URL) {
        host.record(.alreadyInstalled)
        closeFinderWindows(app.mountURL)
        busy = true
        let trash = host.settings().trashDownload
        let engine = engine
        Task { [weak self] in
            let result = await Task.detached { await engine.dismissInstalled(app, trashDownload: trash) }.value
            guard let self else { return }
            self.busy = false
            self.host.record(.installed(succeeded: false, ejected: result.ejected, replacing: false))
            self.alreadyInstalled = installed
            self.showResult(.alreadyInstalled(app, at: installed, ejected: result.ejected,
                                              downloadTrashed: result.downloadTrashed),
                            expires: true)
        }
    }

    private func runningCopies(of app: DiskImageApp) -> [NSRunningApplication] {
        guard let id = app.bundleID else { return [] }
        let me = ProcessInfo.processInfo.processIdentifier
        let image = app.mountURL.path + "/"
        return NSRunningApplication.runningApplications(withBundleIdentifier: id).filter {
            $0.processIdentifier != me && !$0.isTerminated
                && !($0.bundleURL?.path ?? "").hasPrefix(image)
        }
    }

    public func choose(_ choice: DiskImageInstallChoice) {
        switch choice {
        case .install, .replace, .quitAndUpdate:
            guard !busy, case .app(let app) = current else { return }
            runInstall(app, replacing: choice != .install && !app.copies.isEmpty, askedToReplace: true)
        case .undo:
            undo()
        case .openInstalled:
            if let destination = undoable?.destination ?? alreadyInstalled {
                let configuration = NSWorkspace.OpenConfiguration()
                configuration.activates = true
                NSWorkspace.shared.openApplication(at: destination, configuration: configuration)
            }
            clearCard()
        case .openInstaller:
            if case .installer(_, let pkg) = current { NSWorkspace.shared.open(pkg) }
            clearCard()
        case .showImage:
            if let mount = current?.mountURL { NSWorkspace.shared.open(mount) }
            clearCard()
        case .cancel:
            control?.requestCancel()
        case .dismiss:
            if busy {
                control?.requestCancel()
            } else {
                clearCard()
            }
        }
    }

    public func hoverChanged(_ on: Bool) {
        hovering = on
        guard resultUp, resultExpires, !busy else { return }
        stopExpiry()
        if !on { scheduleExpiry(after: 3) }
    }

    private func runInstall(_ app: DiskImageApp, replacing: Bool, askedToReplace: Bool = false) {
        let token = UUID()
        jobToken = token
        let control = DiskImageInstallControl { [weak self] in
            Task { @MainActor in self?.committed(token) }
        }
        self.control = control
        busy = true
        cancelOffered = true
        ejectedWhileBusy = false
        showWorking(app)
        closeFinderWindows(app.mountURL)
        let trashDownload = host.settings().trashDownload
        let replacesSelf = Self.replacesRunningApp(app)
        let engine = engine

        Task { [weak self] in
            guard let self else { return }
            if replacesSelf {
                let result = await Task.detached {
                    await engine.prepareSelfReplacement(app, trashDownload: trashDownload, control: control,
                                                   askedToReplace: askedToReplace)
                }.value
                if result.stagedSelf != nil {
                    self.relaunchSelf(app, result, token)
                } else {
                    self.finish(app, result, token, replacing, [])
                }
                return
            }
            let running = self.runningCopies(of: app)
            let reopen = running.compactMap(\.bundleURL)
            self.reopenActivates = running.contains { $0.isActive }
            if !running.isEmpty {
                let allQuit = await self.quit(running, control: control)
                if control.isCancelled {
                    self.finish(app, DiskImageInstallResult(outcome: .cancelled), token, replacing, reopen)
                    return
                }
                guard allQuit else {
                    self.stillOpen(app, token, reopen)
                    return
                }
            }
            let result = await Task.detached {
                await engine.install(app, replacing: replacing, trashDownload: trashDownload, control: control,
                                     askedToReplace: askedToReplace)
            }.value
            self.finish(app, result, token, replacing, reopen)
        }
    }

    private static func replacesRunningApp(_ app: DiskImageApp) -> Bool {
        guard let id = app.bundleID, id == Bundle.main.bundleIdentifier else { return false }
        return Bundle.main.bundleURL.standardizedFileURL.path == app.destinationURL.standardizedFileURL.path
    }

    private func relaunchSelf(_ app: DiskImageApp, _ result: DiskImageInstallResult, _ token: UUID) {
        guard jobToken == token, let staged = result.stagedSelf else { return }
        cancelOffered = false
        _ = host.present(.restarting(app))
        let work = result.workDirectory
        let spawnSwap = host.spawnSwap
        Task { @MainActor [weak self] in
            let failed: Bool = await Task.detached(priority: .userInitiated) { () -> Bool in
                do {
                    try spawnSwap(staged, work)
                    return false
                } catch {
                    return true
                }
            }.value
            guard let self else { return }
            guard failed else {
                self.host.quitForSwap()
                return
            }
            if let work { try? FileManager.default.removeItem(at: work) }
            if self.host.installedCopyChanged() {
                guard self.jobToken == token else { return }
                self.busy = false
                self.control = nil
                self.jobToken = nil
                self.showResult(.updatedNeedsRestart(app), expires: false)
                return
            }
            self.finish(app, DiskImageInstallResult(outcome: .failed(.copy)), token, true, [])
        }
    }

    private func quit(_ apps: [NSRunningApplication], control: DiskImageInstallControl?) async -> Bool {
        apps.forEach { _ = $0.terminate() }
        let deadline = Date().addingTimeInterval(Self.quitPatience)
        while apps.contains(where: { !$0.isTerminated }) {
            if control?.isCancelled == true || Date() >= deadline { break }
            try? await Task.sleep(nanoseconds: 200_000_000)
        }
        return apps.allSatisfy(\.isTerminated)
    }

    private func committed(_ token: UUID) {
        guard jobToken == token, busy, case .app(let app) = current else { return }
        cancelOffered = false
        showWorking(app)
    }

    private func showWorking(_ app: DiskImageApp) {
        _ = host.present(.working(app, cancellable: cancelOffered))
    }

    private func stillOpen(_ app: DiskImageApp, _ token: UUID, _ reopen: [URL]) {
        guard jobToken == token else { return }
        reopenApps(reopen)
        busy = false
        control = nil
        jobToken = nil
        if !host.present(.stillOpen(app)) { current = nil; advance() }
    }

    private func finish(_ app: DiskImageApp, _ result: DiskImageInstallResult, _ token: UUID,
                        _ replacing: Bool, _ reopen: [URL]) {
        guard jobToken == token else { return }
        let succeeded: Bool
        if case .installed = result.outcome { succeeded = true } else { succeeded = false }
        host.record(.installed(succeeded: succeeded, ejected: result.ejected, replacing: replacing))
        busy = false
        control = nil
        jobToken = nil
        let ejectedMidway = ejectedWhileBusy
        ejectedWhileBusy = false

        if ejectedMidway {
            switch result.outcome {
            case .cancelled, .failed:
                reopenApps(reopen)
                showResult(.ejectedWhileInstalling(app), expires: false)
                return
            case .installed:
                break
            }
        }

        switch result.outcome {
        case .installed:
            let destination = app.destinationURL
            if !reopen.isEmpty { reopenApps([destination]) }
            undoable = Installation(destination: destination, bundleID: app.bundleID, name: app.name,
                                    replaced: result.replaced, wasRunning: reopen)
            showResult(.installed(app, destination: destination, updated: replacing, ejected: result.ejected,
                                  downloadTrashed: result.downloadTrashed, reopened: !reopen.isEmpty),
                       expires: true)
        case .cancelled:
            reopenApps(reopen)
            showResult(.cancelled(app), expires: true)
        case .failed(let failure):
            reopenApps(reopen)
            showResult(.failed(app, failure), expires: false)
        }
    }

    private func reopenApps(_ urls: [URL]) {
        let configuration = NSWorkspace.OpenConfiguration()
        configuration.activates = reopenActivates
        for url in urls {
            NSWorkspace.shared.openApplication(at: url, configuration: configuration)
        }
    }

    private func undo() {
        guard !busy, let installation = undoable else { return }
        busy = true
        stopExpiry()
        let icon = installation.destination.path
        _ = host.present(.undoing(name: installation.name, iconPath: icon))

        let engine = engine
        Task { [weak self] in
            guard let self else { return }
            let running = NSRunningApplication.runningApplications(
                withBundleIdentifier: installation.bundleID ?? "").filter {
                    installation.bundleID != nil && !$0.isTerminated
                        && $0.bundleURL?.path == installation.destination.path
            }
            let quit = running.isEmpty ? true : await self.quit(running, control: nil)
            var undone = false
            if quit {
                undone = await Task.detached {
                    engine.undo(installed: installation.destination, bundleID: installation.bundleID,
                                replaced: installation.replaced)
                }.value
            }
            self.busy = false
            self.undoable = nil
            if undone {
                let restored = installation.replaced.map(\.original)
                if !installation.wasRunning.isEmpty { self.reopenApps(restored) }
                self.showResult(.undone(name: installation.name, restored: restored.first, iconPath: icon),
                                expires: true)
            } else {
                self.showResult(.undoFailed(name: installation.name, iconPath: icon, stillOpen: !quit),
                                expires: false)
            }
        }
    }

    private func showResult(_ card: DiskImageInstallCard, expires: Bool) {
        resultUp = true
        resultExpires = expires
        stopExpiry()
        guard host.present(card) else {
            clearCard()
            return
        }
        if expires && !hovering { scheduleExpiry(after: Self.resultLife) }
    }

    private func stopExpiry() {
        dismissTimer?.invalidate()
        dismissTimer = nil
        dismissPaused = nil
    }

    /// The host calls this when it starts or stops keeping notices on screen.
    public func holdExpiry(_ held: Bool) {
        if held {
            guard let timer = dismissTimer, timer.isValid else { return }
            dismissPaused = max(0, timer.fireDate.timeIntervalSinceNow)
            timer.invalidate()
            dismissTimer = nil
        } else if let left = dismissPaused {
            dismissPaused = nil
            if resultUp, !busy { scheduleExpiry(after: left) }
        }
    }

    private func scheduleExpiry(after seconds: TimeInterval) {
        stopExpiry()
        if host.holdsNotices() {
            dismissPaused = seconds
            return
        }
        dismissTimer = Timer.scheduledTimer(withTimeInterval: seconds, repeats: false) { [weak self] _ in
            Task { @MainActor in
                guard let self, self.resultUp, !self.busy, !self.hovering else { return }
                self.clearCard()
            }
        }
    }

    private func clearCard() {
        stopExpiry()
        resultUp = false
        resultExpires = false
        undoable = nil
        alreadyInstalled = nil
        current = nil
        _ = host.present(nil)
        advance()
    }
}
#endif
