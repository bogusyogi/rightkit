#if os(macOS)
import Darwin
import Foundation

/// Why a swap install stopped. The host words each case.
public enum MacSwapFailure: Error, Equatable, Sendable {
    case notNewer
    case imageLacksApp
    case copyOutOfImageFailed
    case noPreviousCopy
    case copyPreviousFailed
    case lockUnavailable
    case lockHeld
    case journalUnwritable
    case copyIntoFolderFailed
    /// The host's verifier refused the copy beside the installed app; the text is its own.
    case rejected(String)
    case buildUnreadable
    case swapFailed(reason: String)
    case restoredAfterBadLanding
    /// The copy did not land as expected. `keptAt` is the replaced copy that could not be put back.
    case badLanding(keptAt: String?)
}

/// A copy that was deliberately left on disk, for the host's log.
public enum MacSwapNote: Equatable, Sendable {
    case keptOnlyCopy(path: String)
    case couldNotKeepPrevious(path: String, previous: String)
    case couldNotRemove(path: String)
}

/// Replaces an installed app bundle by an atomic rename swap, journalled so an interrupted swap is
/// finished on the next launch, and keeps the replaced copy as the previous one once the new build
/// has run.
public struct MacSwapInstaller: Sendable {
    public let installURL: URL
    public let previousURL: URL
    private let sidePrefix: String
    private let stateFolderProvider: @Sendable () -> URL
    private let runner: any ToolRunning

    /// - Parameters:
    ///   - sidePrefix: name prefix of the copy staged beside `installURL`; a journalled path without
    ///     it, or outside the install folder, is never touched.
    ///   - stateFolder: holds the install lock and the journal.
    public init(
        installURL: URL, previousURL: URL, sidePrefix: String,
        stateFolder: @escaping @Sendable () -> URL, runner: any ToolRunning = SystemToolRunner()
    ) {
        self.installURL = installURL
        self.previousURL = previousURL
        self.sidePrefix = sidePrefix
        self.stateFolderProvider = stateFolder
        self.runner = runner
    }

    private struct SwapJournal: Codable {
        enum Phase: String, Codable {
            case staging
            case swapping
        }
        var phase: Phase
        var side: String
        var build: String?
    }

    private var appName: String { installURL.lastPathComponent }

    /// Copies the app out of a downloaded disk image and verifies the copy.
    public func stage(
        image: URL, workDirectory: URL, version: String, currentVersion: String, verify: (URL) throws -> Void
    ) throws -> URL {
        guard SemanticVersion.isNewer(version, than: currentVersion, allowShort: true) else {
            throw MacSwapFailure.notNewer
        }
        let staged = workDirectory.appendingPathComponent(appName, isDirectory: true)
        try MacDiskImage.withMounted(image, in: workDirectory, runner: runner) { mounted in
            let source = mounted.appendingPathComponent(appName, isDirectory: true)
            guard FileManager.default.fileExists(atPath: source.path) else { throw MacSwapFailure.imageLacksApp }
            do {
                try runner.run("/usr/bin/ditto", [source.path, staged.path])
            } catch {
                throw MacSwapFailure.copyOutOfImageFailed
            }
        }
        try verify(staged)
        return staged
    }

    public func stagePrevious(workDirectory: URL, verify: (URL, _ version: String) throws -> Void) throws -> URL {
        guard let version = previousVersion else { throw MacSwapFailure.noPreviousCopy }
        let staged = workDirectory.appendingPathComponent(appName, isDirectory: true)
        do {
            try runner.run("/usr/bin/ditto", [previousURL.path, staged.path])
        } catch {
            throw MacSwapFailure.copyPreviousFailed
        }
        try verify(staged, version)
        return staged
    }

    public var previousVersion: String? {
        let plist = previousURL.appendingPathComponent("Contents/Info.plist")
        return (NSDictionary(contentsOf: plist) as? [String: Any])?["CFBundleShortVersionString"] as? String
    }

    /// Swaps `staged` over the installed app. `verify` runs again when the copy had to cross volumes.
    /// The install lock is kept until the process exits once the installed app has changed.
    public func swapIn(_ staged: URL, verify: (URL) throws -> Void) throws {
        let fm = FileManager.default
        let lock = try takeInstallLock()
        var keepLock = false
        defer { if !keepLock { close(lock) } }

        let folder = installURL.deletingLastPathComponent()
        let side = folder.appendingPathComponent("\(sidePrefix)\(UUID().uuidString).app", isDirectory: true)
        func abandon(_ failure: MacSwapFailure) -> MacSwapFailure {
            try? fm.removeItem(at: side)
            clearJournal()
            return failure
        }
        try writeJournal(SwapJournal(phase: .staging, side: side.path, build: nil))
        if !(sameVolume(staged, folder) && rename(staged.path, side.path) == 0) {
            do {
                try runner.run("/usr/bin/ditto", [staged.path, side.path])
            } catch {
                throw abandon(.copyIntoFolderFailed)
            }
            do {
                try verify(side)
            } catch {
                throw abandon(.rejected(error.localizedDescription))
            }
        }
        guard let build = Self.buildKey(of: side) else {
            throw abandon(.buildUnreadable)
        }
        do {
            try writeJournal(SwapJournal(phase: .swapping, side: side.path, build: build))
        } catch {
            throw abandon(.journalUnwritable)
        }

        let replacing = fm.fileExists(atPath: installURL.path)
        let flags = UInt32(replacing ? RENAME_SWAP : RENAME_EXCL)
        guard renamex_np(side.path, installURL.path, flags) == 0 else {
            let reason = String(cString: strerror(errno))
            throw abandon(.swapFailed(reason: reason))
        }
        guard Self.buildKey(of: installURL) == build else {
            if replacing, renamex_np(side.path, installURL.path, UInt32(RENAME_SWAP)) == 0 {
                throw abandon(.restoredAfterBadLanding)
            }
            keepLock = true
            throw MacSwapFailure.badLanding(keptAt: replacing ? side.path : nil)
        }
        keepLock = true
    }

    /// Run at launch: completes or cleans up a swap the last process started.
    public func finishPendingSwap(runningBuild: String, note: (MacSwapNote) -> Void = { _ in }) {
        guard let journal = readJournal() else { return }
        let side = URL(fileURLWithPath: journal.side).standardizedFileURL
        guard side.deletingLastPathComponent().path == installURL.deletingLastPathComponent().path,
              side.lastPathComponent.hasPrefix(sidePrefix), side.pathExtension == "app",
              side.path != installURL.path else {
            clearJournal()
            return
        }
        guard let lock = try? takeInstallLock() else { return }
        defer { close(lock) }
        let fm = FileManager.default
        let swapped = journal.phase == .swapping && journal.build != nil
            && Self.buildKey(of: installURL) == journal.build
        if swapped {
            guard runningBuild == journal.build else { return }
            guard keepPrevious(side, note: note) else { return }
        } else if journal.phase == .staging {
            guard removeCopy(side, note: note) else { return }
        } else if let sideBuild = Self.buildKey(of: side), sideBuild == journal.build,
                  let installed = Self.buildKey(of: installURL), installed != journal.build {
            try? fm.removeItem(at: side)
        } else {
            note(.keptOnlyCopy(path: side.path))
            return
        }
        clearJournal()
    }

    private func keepPrevious(_ replaced: URL, note: (MacSwapNote) -> Void) -> Bool {
        let fm = FileManager.default
        guard fm.fileExists(atPath: replaced.path) else { return true }
        let replacing = fm.fileExists(atPath: previousURL.path)
        let flags = UInt32(replacing ? RENAME_SWAP : RENAME_EXCL)
        guard renamex_np(replaced.path, previousURL.path, flags) == 0 else {
            note(.couldNotKeepPrevious(path: replaced.path, previous: previousURL.path))
            return false
        }
        guard replacing else { return true }
        guard removeCopy(replaced, note: note) else {
            do {
                try writeJournal(SwapJournal(phase: .staging, side: replaced.path, build: nil))
            } catch {
                clearJournal()
            }
            return false
        }
        return true
    }

    private func removeCopy(_ copy: URL, note: (MacSwapNote) -> Void) -> Bool {
        guard FileManager.default.fileExists(atPath: copy.path) else { return true }
        do {
            try FileManager.default.removeItem(at: copy)
            return true
        } catch {
            note(.couldNotRemove(path: copy.path))
            return false
        }
    }

    /// A new empty folder in the temporary folder, named `prefix` and a UUID.
    public static func makeWorkDirectory(prefix: String) throws -> URL {
        let directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("\(prefix)\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        return directory
    }

    /// The same key for the running copy, from what its bundle holds in memory.
    public static func runningBuildKey(of bundle: Bundle = .main) -> String {
        let short = bundle.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? ""
        let build = bundle.object(forInfoDictionaryKey: "CFBundleVersion") as? String ?? ""
        return "\(short)+\(build)"
    }

    /// Whether the bundle at `installed` is another build than the one running. An unreadable bundle is not.
    public static func isReplaced(at installed: URL, running: String = runningBuildKey()) -> Bool {
        guard let onDisk = buildKey(of: installed) else { return false }
        return onDisk != running
    }

    /// `CFBundleShortVersionString+CFBundleVersion`, read from disk (not from a cached `Bundle`).
    public static func buildKey(of bundle: URL) -> String? {
        let plist = bundle.appendingPathComponent("Contents/Info.plist")
        guard let info = NSDictionary(contentsOf: plist) as? [String: Any],
              let build = info["CFBundleVersion"] as? String else { return nil }
        return "\(info["CFBundleShortVersionString"] as? String ?? "")+\(build)"
    }

    private var journalURL: URL { stateFolderProvider().appendingPathComponent("update-swap.json") }

    private func takeInstallLock() throws -> Int32 {
        let folder = stateFolderProvider()
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let fd = open(folder.appendingPathComponent("update.lock").path, O_CREAT | O_RDWR | O_CLOEXEC, 0o600)
        guard fd >= 0 else { throw MacSwapFailure.lockUnavailable }
        guard flock(fd, LOCK_EX | LOCK_NB) == 0 else {
            close(fd)
            throw MacSwapFailure.lockHeld
        }
        return fd
    }

    private func writeJournal(_ journal: SwapJournal) throws {
        do {
            let data = try JSONEncoder().encode(journal)
            try data.write(to: journalURL, options: .atomic)
        } catch {
            throw MacSwapFailure.journalUnwritable
        }
    }

    private func readJournal() -> SwapJournal? {
        guard let data = try? Data(contentsOf: journalURL) else { return nil }
        guard let journal = try? JSONDecoder().decode(SwapJournal.self, from: data) else {
            clearJournal()
            return nil
        }
        return journal
    }

    private func clearJournal() {
        try? FileManager.default.removeItem(at: journalURL)
    }

    private func sameVolume(_ a: URL, _ b: URL) -> Bool {
        let key: Set<URLResourceKey> = [.volumeIdentifierKey]
        guard let x = try? a.resourceValues(forKeys: key).volumeIdentifier as? NSObject,
              let y = try? b.resourceValues(forKeys: key).volumeIdentifier as? NSObject else { return false }
        return x.isEqual(y)
    }
}
#endif
