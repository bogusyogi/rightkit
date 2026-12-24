#if os(macOS)
import Darwin
import Foundation
import Security

public struct DiskImageVersion: Sendable, Equatable {
    public var short: String?
    public var build: String?

    public init(short: String?, build: String?) {
        self.short = short
        self.build = build
    }

    public var display: String? { short ?? build }

    public func isSameRelease(as other: DiskImageVersion) -> Bool {
        guard display != nil, other.display != nil else { return false }
        return !isNewer(than: other) && !other.isNewer(than: self)
    }

    public func labelled(comparedWith other: DiskImageVersion) -> String? {
        guard let short else { return build }
        if let build, other.short == short, other.build != nil { return "\(short) (build \(build))" }
        return short
    }

    public func isNewer(than other: DiskImageVersion) -> Bool {
        if let a = short, let b = other.short, a != b {
            return a.compare(b, options: .numeric) == .orderedDescending
        }
        if let a = build, let b = other.build, a != b {
            return a.compare(b, options: .numeric) == .orderedDescending
        }
        return false
    }
}

public struct DiskImageFileID: Equatable, Sendable {
    public let device: UInt64
    public let inode: UInt64

    public init?(of url: URL) {
        guard let attributes = try? FileManager.default.attributesOfItem(atPath: url.path),
              (attributes[.type] as? FileAttributeType) == .typeRegular,
              let device = (attributes[.systemNumber] as? NSNumber)?.uint64Value,
              let inode = (attributes[.systemFileNumber] as? NSNumber)?.uint64Value
        else { return nil }
        self.device = device
        self.inode = inode
    }
}

public struct DiskImageInstalledCopy: Sendable {
    public let url: URL
    public let version: DiskImageVersion
}

extension DiskImageApp {
    /// The version already installed: that of the first copy naming a release version, else the first copy's.
    public var installedVersion: DiskImageVersion? { Self.installedVersion(of: copies) }

    static func installedVersion(of copies: [DiskImageInstalledCopy]) -> DiskImageVersion? {
        (copies.first { $0.version.short != nil } ?? copies.first)?.version
    }
}

public struct DiskImageTrashedCopy: Sendable {
    public let original: URL
    public let inTrash: URL
}

public struct DiskImageApp: Sendable {
    public let mountURL: URL
    public let appURL: URL
    public let imageURL: URL
    public let imageID: DiskImageFileID?
    public let name: String
    public let bundleID: String?
    public let version: DiskImageVersion
    public let signatureValid: Bool
    public let notarized: Bool
    /// An installed copy is signed by a developer team that did not sign this app.
    public let differentPublisher: Bool
    /// An installed copy names no developer team, so who published it cannot be compared.
    public let publisherUnknown: Bool
    /// Installing this would take the place of the running app, which another team signed.
    public let refusedByRunningApp: Bool
    public let copies: [DiskImageInstalledCopy]
    public let nameTaken: Bool
    public let destinationURL: URL

    public var trusted: Bool { signatureValid && notarized }
}

/// Why a mounted image holds nothing to install.
public enum DiskImageUnsupportedReason: Sendable {
    case appInsideFolder
    case nothingInstallable
}

public enum DiskImageContents: Sendable {
    case app(DiskImageApp)
    case installer(mountURL: URL, pkgURL: URL)
    case several(mountURL: URL)
    case unsupported(mountURL: URL, reason: DiskImageUnsupportedReason)

    public var mountURL: URL {
        switch self {
        case .app(let app): return app.mountURL
        case .installer(let mount, _): return mount
        case .several(let mount): return mount
        case .unsupported(let mount, _): return mount
        }
    }
}

public enum DiskImageFailure: Sendable {
    case occupied
    case copy
    case verification
    case replace
}

public enum DiskImageOutcome: Sendable {
    case installed
    case cancelled
    case failed(DiskImageFailure)
}

public struct DiskImageInstallResult: Sendable {
    public let outcome: DiskImageOutcome
    public var replaced: [DiskImageTrashedCopy] = []
    public var ejected = false
    public var downloadTrashed = false
    public var stagedSelf: URL?
    public var workDirectory: URL?

    public init(outcome: DiskImageOutcome) {
        self.outcome = outcome
    }

    init(outcome: DiskImageOutcome, replaced: [DiskImageTrashedCopy]) {
        self.outcome = outcome
        self.replaced = replaced
    }
}

public final class DiskImageInstallControl: @unchecked Sendable {
    private let lock = NSLock()
    private var cancelled = false
    private var committed = false
    private var children = Set<pid_t>()
    private let onCommit: (@Sendable () -> Void)?

    public init(onCommit: (@Sendable () -> Void)? = nil) {
        self.onCommit = onCommit
    }

    public var isCancelled: Bool {
        lock.lock(); defer { lock.unlock() }
        return cancelled
    }

    @discardableResult
    public func requestCancel() -> Bool {
        lock.lock(); defer { lock.unlock() }
        guard !committed else { return false }
        cancelled = true
        for pid in children { kill(pid, SIGTERM) }
        return true
    }

    public func commit() -> Bool {
        lock.lock()
        if cancelled { lock.unlock(); return false }
        committed = true
        lock.unlock()
        onCommit?()
        return true
    }

    fileprivate func track(_ pid: pid_t) {
        lock.lock(); defer { lock.unlock() }
        if cancelled { kill(pid, SIGTERM) } else { children.insert(pid) }
    }

    fileprivate func untrack(_ pid: pid_t) {
        lock.lock(); defer { lock.unlock() }
        children.remove(pid)
    }
}

/// Reads a mounted disk image and installs the one app on it: copy, verify, then an exclusive rename
/// into the applications folder, with replaced copies moved to the Trash.
public struct DiskImageEngine: Sendable {
    public let applicationsFolder: URL
    var runningApp = Bundle.main.bundleURL
    private let selfInstallPrefix: String
    private let releaseVolume: @Sendable (URL) async -> Void
    private let notice: @Sendable (DiskImageArbiterNotice) -> Void

    /// - Parameters:
    ///   - selfInstallPrefix: name prefix of the temporary folder for an app replacing itself.
    ///   - releaseVolume: closes whatever the host knows holds the volume, before it is ejected.
    public init(
        selfInstallPrefix: String,
        applicationsFolder: URL = URL(fileURLWithPath: "/Applications", isDirectory: true),
        releaseVolume: @escaping @Sendable (URL) async -> Void = { _ in },
        notice: @escaping @Sendable (DiskImageArbiterNotice) -> Void = { _ in }
    ) {
        self.selfInstallPrefix = selfInstallPrefix
        self.applicationsFolder = applicationsFolder
        self.releaseVolume = releaseVolume
        self.notice = notice
    }

    private struct Output {
        let status: Int32
        let data: Data
        var text: String { String(decoding: data, as: UTF8.self) }
    }

    public func inspect(mountedAt mountURL: URL) -> DiskImageContents? {
        guard let imageURL = backingImage(of: mountURL) else { return nil }
        let keys: [URLResourceKey] = [.isSymbolicLinkKey]
        let items = (try? FileManager.default.contentsOfDirectory(
            at: mountURL, includingPropertiesForKeys: keys, options: [.skipsHiddenFiles])) ?? []
        guard !items.isEmpty else { return nil }
        let real = items.filter { (try? $0.resourceValues(forKeys: [.isSymbolicLinkKey]).isSymbolicLink) != true }
        let apps = real.filter { $0.pathExtension.lowercased() == "app" }
        let packages = real.filter { ["pkg", "mpkg"].contains($0.pathExtension.lowercased()) }

        if apps.count > 1 { return .several(mountURL: mountURL) }
        if let appURL = apps.first { return .app(describe(appURL, on: mountURL, image: imageURL)) }
        if let pkg = packages.first { return .installer(mountURL: mountURL, pkgURL: pkg) }
        return .unsupported(mountURL: mountURL, reason: unsupportedReason(in: real))
    }

    private func unsupportedReason(in items: [URL]) -> DiskImageUnsupportedReason {
        let folders = items.filter { (try? $0.resourceValues(forKeys: [.isDirectoryKey]).isDirectory) == true }
        let nested = folders.contains { folder in
            let inside = (try? FileManager.default.contentsOfDirectory(
                at: folder, includingPropertiesForKeys: nil, options: [.skipsHiddenFiles])) ?? []
            return inside.contains { $0.pathExtension.lowercased() == "app" }
        }
        if nested {
            return .appInsideFolder
        }
        return .nothingInstallable
    }

    public func holdsInstallable(mountedAt mountURL: URL) -> Bool {
        let items = (try? FileManager.default.contentsOfDirectory(
            at: mountURL, includingPropertiesForKeys: [.isSymbolicLinkKey], options: [.skipsHiddenFiles])) ?? []
        let real = items.filter { (try? $0.resourceValues(forKeys: [.isSymbolicLinkKey]).isSymbolicLink) != true }
        let apps = real.filter { $0.pathExtension.lowercased() == "app" }.count
        let packages = real.filter { ["pkg", "mpkg"].contains($0.pathExtension.lowercased()) }.count
        guard apps == 1 || (apps == 0 && packages > 0) else { return false }
        return backingImage(of: mountURL) != nil
    }

    public func isAttachedImage(mountedAt mountURL: URL) -> Bool {
        backingImage(of: mountURL) != nil
    }

    private func backingImage(of mountURL: URL) -> URL? {
        guard let output = run("/usr/bin/hdiutil", ["info", "-plist"]), output.status == 0,
              let plist = try? PropertyListSerialization.propertyList(from: output.data, format: nil),
              let images = (plist as? [String: Any])?["images"] as? [[String: Any]]
        else { return nil }
        let target = mountURL.resolvingSymlinksInPath().path
        for image in images {
            guard let entities = image["system-entities"] as? [[String: Any]],
                  let path = image["image-path"] as? String else { continue }
            let mounted = entities.contains { entity in
                guard let point = entity["mount-point"] as? String else { return false }
                return URL(fileURLWithPath: point).resolvingSymlinksInPath().path == target
            }
            if mounted { return URL(fileURLWithPath: path) }
        }
        return nil
    }

    func describe(_ appURL: URL, on mountURL: URL, image imageURL: URL) -> DiskImageApp {
        let info = infoDictionary(of: appURL)
        let bundleID = info["CFBundleIdentifier"] as? String
        let name = (info["CFBundleDisplayName"] as? String)
            ?? (info["CFBundleName"] as? String)
            ?? appURL.deletingPathExtension().lastPathComponent
        let signature = signatureIsValid(appURL)
        let notarized = signature && gatekeeperNotarizes(appURL, control: nil)

        let copies = installedCopies(bundleID: bundleID)
        let destination = applicationsFolder.appendingPathComponent(appURL.lastPathComponent)
        let occupied = FileManager.default.fileExists(atPath: destination.path)
        let isCopy = copies.contains { $0.url.path == destination.path }

        return DiskImageApp(
            mountURL: mountURL, appURL: appURL, imageURL: imageURL,
            imageID: DiskImageFileID(of: imageURL),
            name: name, bundleID: bundleID, version: version(from: info),
            signatureValid: signature, notarized: notarized,
            differentPublisher: isFromDifferentPublisher(appURL, than: copies.map(\.url)),
            publisherUnknown: copies.contains { teamIdentifier(of: $0.url) == nil },
            refusedByRunningApp: isFromDifferentPublisher(appURL, than: copies.map(\.url).filter(isRunningApp)),
            copies: copies, nameTaken: occupied && !isCopy, destinationURL: destination)
    }

    private func infoDictionary(of appURL: URL) -> [String: Any] {
        let plist = appURL.appendingPathComponent("Contents/Info.plist")
        return (NSDictionary(contentsOf: plist) as? [String: Any]) ?? [:]
    }

    private func version(from info: [String: Any]) -> DiskImageVersion {
        DiskImageVersion(short: info["CFBundleShortVersionString"] as? String,
                         build: info["CFBundleVersion"] as? String)
    }

    public func installedCopies(bundleID: String?) -> [DiskImageInstalledCopy] {
        guard let bundleID else { return [] }
        let entries = (try? FileManager.default.contentsOfDirectory(
            at: applicationsFolder, includingPropertiesForKeys: nil, options: [.skipsHiddenFiles])) ?? []
        return entries.compactMap { url in
            guard url.pathExtension.lowercased() == "app" else { return nil }
            let info = infoDictionary(of: url)
            guard info["CFBundleIdentifier"] as? String == bundleID else { return nil }
            return DiskImageInstalledCopy(url: url, version: version(from: info))
        }
    }

    public func signatureIsValid(_ appURL: URL) -> Bool {
        var code: SecStaticCode?
        guard SecStaticCodeCreateWithPath(appURL as CFURL, SecCSFlags(), &code) == errSecSuccess,
              let code else { return false }
        let flags = SecCSFlags(rawValue: kSecCSStrictValidate | kSecCSCheckNestedCode | kSecCSCheckAllArchitectures)
        return SecStaticCodeCheckValidity(code, flags, nil) == errSecSuccess
    }

    func teamIdentifier(of appURL: URL) -> String? {
        var code: SecStaticCode?
        var information: CFDictionary?
        guard SecStaticCodeCreateWithPath(appURL as CFURL, SecCSFlags(), &code) == errSecSuccess, let code,
              SecCodeCopySigningInformation(code, SecCSFlags(rawValue: kSecCSSigningInformation),
                                            &information) == errSecSuccess
        else { return nil }
        return (information as? [String: Any])?[kSecCodeInfoTeamIdentifier as String] as? String
    }

    /// A copy with no team names no publisher and is not compared.
    private func isFromDifferentPublisher(_ appURL: URL, than installed: [URL]) -> Bool {
        installed.contains { url in
            guard let team = teamIdentifier(of: url) else { return false }
            return !isSigned(appURL, byTeam: team)
        }
    }

    private func isRunningApp(_ url: URL) -> Bool {
        url.resolvingSymlinksInPath().path == runningApp.resolvingSymlinksInPath().path
    }

    /// Checked against Apple's certificate chain: the team an app merely claims can be made up.
    func isSigned(_ appURL: URL, byTeam team: String) -> Bool {
        guard team.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber) }) else { return false }
        let text = "anchor apple generic and certificate leaf[subject.OU] = \"\(team)\""
        var code: SecStaticCode?
        var requirement: SecRequirement?
        guard SecStaticCodeCreateWithPath(appURL as CFURL, SecCSFlags(), &code) == errSecSuccess, let code,
              SecRequirementCreateWithString(text as CFString, SecCSFlags(), &requirement) == errSecSuccess,
              let requirement else { return false }
        let flags = SecCSFlags(rawValue: kSecCSStrictValidate | kSecCSCheckAllArchitectures)
        return SecStaticCodeCheckValidity(code, flags, requirement) == errSecSuccess
    }

    public func gatekeeperNotarizes(_ appURL: URL, control: DiskImageInstallControl?) -> Bool {
        guard let output = run("/usr/sbin/spctl", ["-a", "-vv", "-t", "exec", appURL.path],
                               control: control, mergeError: true),
              output.status == 0 else { return false }
        return output.text.contains("Notarized Developer ID")
    }

    public func install(_ app: DiskImageApp, replacing: Bool, trashDownload: Bool,
                        control: DiskImageInstallControl) async -> DiskImageInstallResult {
        await install(app, replacing: replacing, trashDownload: trashDownload, control: control,
                      askedToReplace: false)
    }

    /// `askedToReplace`: the user was shown this image and chose to replace.
    func install(_ app: DiskImageApp, replacing: Bool, trashDownload: Bool,
                 control: DiskImageInstallControl, askedToReplace: Bool) async -> DiskImageInstallResult {
        let fm = FileManager.default
        let destination = app.destinationURL

        let copies = installedCopies(bundleID: app.bundleID)
        let occupied = fm.fileExists(atPath: destination.path)
        let occupiedByCopy = copies.contains { $0.url.path == destination.path }
        if replacing {
            if occupied && !occupiedByCopy { return .init(outcome: .failed(.occupied)) }
        } else if occupied || !copies.isEmpty {
            return .init(outcome: .failed(.occupied))
        }
        if control.isCancelled { return .init(outcome: .cancelled) }

        guard let staging = makeStagingFolder(beside: applicationsFolder) else {
            return .init(outcome: .failed(.copy))
        }
        let staged = staging.appendingPathComponent(destination.lastPathComponent)

        let copied = run("/usr/bin/ditto", [app.appURL.path, staged.path], control: control)
        if control.isCancelled { discard(staging); return .init(outcome: .cancelled) }
        guard copied?.status == 0 else { discard(staging); return .init(outcome: .failed(.copy)) }

        let sameApp = infoDictionary(of: staged)["CFBundleIdentifier"] as? String == app.bundleID
        var passes = sameApp
        if passes && app.signatureValid { passes = signatureIsValid(staged) }
        if passes && app.trusted { passes = gatekeeperNotarizes(staged, control: control) }
        // A different publisher already reported was put to the user, who chose to replace anyway.
        // That choice never covers the running app, whatever name the image gives its copy.
        let compared = copies.map(\.url).filter { !app.differentPublisher || isRunningApp($0) }
        if passes { passes = !isFromDifferentPublisher(staged, than: compared) }
        // With neither flag set every copy named a team; one that has lost it is not replaced unasked.
        if passes && !askedToReplace && !app.differentPublisher && !app.publisherUnknown {
            passes = !copies.contains { teamIdentifier(of: $0.url) == nil }
        }
        if control.isCancelled { discard(staging); return .init(outcome: .cancelled) }
        guard passes else { discard(staging); return .init(outcome: .failed(.verification)) }

        var trashed: [DiskImageTrashedCopy] = []
        if replacing {
            for copy in copies {
                var landed: NSURL?
                do {
                    try fm.trashItem(at: copy.url, resultingItemURL: &landed)
                } catch {
                    putBack(trashed); discard(staging)
                    return .init(outcome: .failed(.replace))
                }
                if let landed { trashed.append(.init(original: copy.url, inTrash: landed as URL)) }
                if control.isCancelled { putBack(trashed); discard(staging); return .init(outcome: .cancelled) }
            }
        }

        guard control.commit() else {
            putBack(trashed); discard(staging)
            return .init(outcome: .cancelled)
        }
        guard renameWithoutOverwriting(staged, to: destination) else {
            putBack(trashed); discard(staging)
            return .init(outcome: .failed(.copy))
        }
        discard(staging)

        var result = DiskImageInstallResult(outcome: .installed, replaced: trashed)
        result.ejected = await eject(app.mountURL)
        if trashDownload, result.ejected, let id = app.imageID, DiskImageFileID(of: app.imageURL) == id {
            result.downloadTrashed = (try? fm.trashItem(at: app.imageURL, resultingItemURL: nil)) != nil
        }
        return result
    }

    public func dismissInstalled(_ app: DiskImageApp, trashDownload: Bool) async -> DiskImageInstallResult {
        var result = DiskImageInstallResult(outcome: .installed)
        result.ejected = await eject(app.mountURL)
        if trashDownload, result.ejected, let id = app.imageID, DiskImageFileID(of: app.imageURL) == id {
            result.downloadTrashed = (try? FileManager.default.trashItem(at: app.imageURL, resultingItemURL: nil)) != nil
        }
        return result
    }

    public func prepareSelfReplacement(_ app: DiskImageApp, trashDownload: Bool,
                                       control: DiskImageInstallControl,
                                       askedToReplace: Bool = false) async -> DiskImageInstallResult {
        let fm = FileManager.default
        if control.isCancelled { return .init(outcome: .cancelled) }
        let work = fm.temporaryDirectory
            .appendingPathComponent("\(selfInstallPrefix)\(UUID().uuidString)", isDirectory: true)
        guard (try? fm.createDirectory(at: work, withIntermediateDirectories: true)) != nil else {
            return .init(outcome: .failed(.copy))
        }
        let staged = work.appendingPathComponent(app.destinationURL.lastPathComponent)
        func abandon(_ outcome: DiskImageOutcome) -> DiskImageInstallResult {
            try? fm.removeItem(at: work)
            return .init(outcome: outcome)
        }

        let copied = run("/usr/bin/ditto", [app.appURL.path, staged.path], control: control)
        if control.isCancelled { return abandon(.cancelled) }
        guard copied?.status == 0 else { return abandon(.failed(.copy)) }

        var passes = infoDictionary(of: staged)["CFBundleIdentifier"] as? String == app.bundleID
        if passes && app.signatureValid { passes = signatureIsValid(staged) }
        if passes && app.trusted { passes = gatekeeperNotarizes(staged, control: control) }
        // The running app is never swapped for another publisher's, asked or not.
        if passes { passes = !isFromDifferentPublisher(staged, than: [app.destinationURL]) }
        if passes && !askedToReplace && !app.differentPublisher && !app.publisherUnknown {
            passes = teamIdentifier(of: app.destinationURL) != nil
        }
        if control.isCancelled { return abandon(.cancelled) }
        guard passes else { return abandon(.failed(.verification)) }
        guard control.commit() else { return abandon(.cancelled) }

        var result = DiskImageInstallResult(outcome: .installed)
        result.stagedSelf = staged
        result.workDirectory = work
        result.ejected = await eject(app.mountURL)
        if trashDownload, result.ejected, let id = app.imageID, DiskImageFileID(of: app.imageURL) == id {
            result.downloadTrashed = (try? fm.trashItem(at: app.imageURL, resultingItemURL: nil)) != nil
        }
        return result
    }

    public func undo(installed: URL, bundleID: String?, replaced: [DiskImageTrashedCopy]) -> Bool {
        let fm = FileManager.default
        guard fm.fileExists(atPath: installed.path),
              infoDictionary(of: installed)["CFBundleIdentifier"] as? String == bundleID else { return false }
        for old in replaced {
            guard fm.fileExists(atPath: old.inTrash.path),
                  infoDictionary(of: old.inTrash)["CFBundleIdentifier"] as? String == bundleID,
                  old.original.path == installed.path || !fm.fileExists(atPath: old.original.path)
            else { return false }
        }
        guard (try? fm.trashItem(at: installed, resultingItemURL: nil)) != nil else { return false }
        var allBack = true
        for old in replaced where !renameWithoutOverwriting(old.inTrash, to: old.original) {
            allBack = false
        }
        return allBack
    }

    public func eject(_ mountURL: URL) async -> Bool {
        await releaseVolume(mountURL)
        if !FileManager.default.fileExists(atPath: mountURL.path) { return true }
        return DiskImageArbiter.detach(mountURL, notice: notice)
    }

    private func makeStagingFolder(beside folder: URL) -> URL? {
        let fm = FileManager.default
        if let temporary = try? fm.url(for: .itemReplacementDirectory, in: .userDomainMask,
                                       appropriateFor: folder, create: true) {
            if sameVolume(temporary, folder) { return temporary }
            rmdir(temporary.path)
        }
        let hidden = folder.appendingPathComponent(".staging-\(UUID().uuidString)", isDirectory: true)
        do {
            try fm.createDirectory(at: hidden, withIntermediateDirectories: false)
            return hidden
        } catch { return nil }
    }

    private func sameVolume(_ a: URL, _ b: URL) -> Bool {
        let key: Set<URLResourceKey> = [.volumeIdentifierKey]
        guard let x = try? a.resourceValues(forKeys: key).volumeIdentifier as? NSObject,
              let y = try? b.resourceValues(forKeys: key).volumeIdentifier as? NSObject else { return false }
        return x.isEqual(y)
    }

    /// The folder is this install's own and holds only its copy, so it is deleted, not put in the Trash.
    private func discard(_ staging: URL) {
        try? FileManager.default.removeItem(at: staging)
    }

    private func renameWithoutOverwriting(_ from: URL, to: URL) -> Bool {
        let exclusive: UInt32 = 0x4
        return renamex_np(from.path, to.path, exclusive) == 0
    }

    private func putBack(_ trashed: [DiskImageTrashedCopy]) {
        for old in trashed { _ = renameWithoutOverwriting(old.inTrash, to: old.original) }
    }

    private func run(_ path: String, _ arguments: [String],
                            control: DiskImageInstallControl? = nil,
                            mergeError: Bool = false) -> Output? {
        if control?.isCancelled == true { return nil }
        let process = Process()
        process.executableURL = URL(fileURLWithPath: path)
        process.arguments = arguments
        let pipe = Pipe()
        process.standardOutput = pipe
        process.standardError = mergeError ? pipe : FileHandle.nullDevice
        process.standardInput = FileHandle.nullDevice
        do { try process.run() } catch { return nil }
        let pid = process.processIdentifier
        control?.track(pid)
        let data = pipe.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        control?.untrack(pid)
        return Output(status: process.terminationStatus, data: data)
    }
}
#endif
