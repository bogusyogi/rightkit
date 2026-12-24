import Foundation

#if os(macOS)
import AppKit
import ServiceManagement

/// Registration state of a login item, independent of `ServiceManagement` types.
public enum RightKitLoginItemStatus: String, Sendable, Equatable {
    case enabled
    /// Registered, but the user must approve it in System Settings > Login Items.
    case requiresApproval
    case notRegistered
    /// The service's plist or app was not found (a copy that is not where it must be).
    case notFound

    init(_ status: SMAppService.Status) {
        switch status {
        case .enabled: self = .enabled
        case .requiresApproval: self = .requiresApproval
        case .notRegistered: self = .notRegistered
        case .notFound: self = .notFound
        @unknown default: self = .notFound
        }
    }
}

public enum RightKitLoginItemError: Error, Equatable, Sendable {
    /// The running copy is not at the one path allowed to own the login item.
    case notAtExpectedInstallPath(expected: String, actual: String)
    case registrationFailed(String)
}

/// What to do after a register or unregister attempt, given whether the call threw and the status
/// read afterwards. Pure.
public struct RightKitLoginItemOutcome: Equatable, Sendable {
    /// The call's failure should be reported. A throw is ignored when the status shows the item is
    /// enabled or only waiting for approval: the system's answer wins over the exception.
    public var reportsError: Bool
    /// Point the user at Login Items settings.
    public var opensSettings: Bool
    /// The item is enabled now (the value to show in a switch).
    public var isEnabled: Bool

    public static func afterRegister(threw: Bool, status: RightKitLoginItemStatus) -> RightKitLoginItemOutcome {
        RightKitLoginItemOutcome(
            reportsError: threw && status != .enabled && status != .requiresApproval,
            opensSettings: status == .requiresApproval,
            isEnabled: status == .enabled)
    }
}

/// Start-at-login through `SMAppService` (macOS 13+). Registering changes only this app's own login
/// item; it never touches another app's items or any privacy grant.
public struct RightKitLoginItem: Sendable {
    public enum Kind: Equatable, Sendable {
        case mainApp
        case agent(plistName: String)
        case daemon(plistName: String)
    }

    public let kind: Kind
    /// macOS keys login items, background items and privacy grants to path and identity, so a copy
    /// running from a build folder, a QA temp install or a mounted dmg must never register: that would
    /// re-point the one registration at a path that goes away. When set, `setEnabled` refuses unless
    /// the running bundle is exactly here.
    public let requiredInstallPath: String?
    /// False compares the running bundle with `requiredInstallPath` as written, so a link at that path
    /// does not admit the copy it points to.
    public let followsInstallPathLinks: Bool

    public init(kind: Kind = .mainApp, requiredInstallPath: String? = nil, followsInstallPathLinks: Bool = true) {
        self.kind = kind
        self.requiredInstallPath = requiredInstallPath
        self.followsInstallPathLinks = followsInstallPathLinks
    }

    private var service: SMAppService {
        switch kind {
        case .mainApp: SMAppService.mainApp
        case .agent(let name): SMAppService.agent(plistName: name)
        case .daemon(let name): SMAppService.daemon(plistName: name)
        }
    }

    public var status: RightKitLoginItemStatus { RightKitLoginItemStatus(service.status) }
    public var isEnabled: Bool { status == .enabled }

    /// Whether `bundleURL` (symlinks resolved) is exactly `expectedPath`, itself resolved only with
    /// `followingLinks`. Pure.
    public static func isInstalled(bundleURL: URL, at expectedPath: String, followingLinks: Bool = true) -> Bool {
        let expected = followingLinks ? URL(fileURLWithPath: expectedPath).resolvingSymlinksInPath().path : expectedPath
        return bundleURL.resolvingSymlinksInPath().path == expected
    }

    /// True when this process may own the login item: no required path, or running from it.
    public var isAtRequiredInstallPath: Bool {
        guard let requiredInstallPath else { return true }
        return Self.isInstalled(
            bundleURL: Bundle.main.bundleURL, at: requiredInstallPath, followingLinks: followsInstallPathLinks)
    }

    /// Registers or unregisters, then reads the status back. Throws `notAtExpectedInstallPath` before
    /// touching anything when the install-path rule fails (unregistering is always allowed).
    /// A thrown system error is returned as `error` only when the status does not
    /// already show success or pending approval. A failed unregister is reported while the item is still
    /// enabled, or with `reportsUnlessUnregistered` in every state but not registered.
    @discardableResult
    public func setEnabled(_ enabled: Bool, reportsUnlessUnregistered: Bool = false) throws -> (status: RightKitLoginItemStatus, outcome: RightKitLoginItemOutcome, error: String?) {
        if enabled, !isAtRequiredInstallPath {
            throw RightKitLoginItemError.notAtExpectedInstallPath(
                expected: requiredInstallPath ?? "", actual: Bundle.main.bundleURL.resolvingSymlinksInPath().path)
        }
        var failure: String?
        do {
            if enabled { try service.register() } else { try service.unregister() }
        } catch {
            failure = error.localizedDescription
        }
        let status = self.status
        let outcome = enabled
            ? RightKitLoginItemOutcome.afterRegister(threw: failure != nil, status: status)
            : RightKitLoginItemOutcome(
                reportsError: failure != nil
                    && (reportsUnlessUnregistered ? status != .notRegistered : status == .enabled),
                opensSettings: false, isEnabled: status == .enabled)
        return (status, outcome, outcome.reportsError ? failure : nil)
    }

    /// Opens System Settings > Login Items.
    @MainActor
    public static func openSystemSettings() {
        SMAppService.openSystemSettingsLoginItems()
    }

    /// The running app as a login item (`SMAppService.mainApp`).
    public static var status: RightKitPermissionStatus {
        switch SMAppService.mainApp.status {
        case .enabled: return .granted
        case .requiresApproval: return .needsApproval
        case .notRegistered: return .off
        case .notFound: return .unknown
        @unknown default: return .unknown
        }
    }

    public static var isEnabled: Bool { status == .granted }

    public static func register() throws { try SMAppService.mainApp.register() }

    public static func unregister() throws { try SMAppService.mainApp.unregister() }

    /// Registers or unregisters the running app. Refused both ways, before anything is touched, unless
    /// the app runs from `path`.
    public static func set(_ enabled: Bool, onlyFrom path: String) throws {
        guard isInstalled(bundleURL: Bundle.main.bundleURL, at: path) else {
            throw RightKitLoginItemError.notAtExpectedInstallPath(
                expected: path, actual: Bundle.main.bundleURL.resolvingSymlinksInPath().path)
        }
        if enabled { try register() } else { try unregister() }
    }

    /// Why `set` did not go through.
    public struct Refusal {
        /// What a switch should show now.
        public let isEnabled: Bool
        /// The system's error; nil when the app is not running from the required path.
        public let systemError: (any Error)?

        init(_ error: any Error, isEnabled: Bool) {
            self.isEnabled = isEnabled
            systemError = error is RightKitLoginItemError ? nil : error
        }
    }

    /// `set`, answering nil when it went through.
    public static func refusal(setting enabled: Bool, onlyFrom path: String) -> Refusal? {
        do {
            try set(enabled, onlyFrom: path)
            return nil
        } catch {
            return Refusal(error, isEnabled: isEnabled)
        }
    }
}

/// What happened while retiring an agent an earlier build registered.
public enum RightKitRetiredAgentEvent: Equatable, Sendable {
    case retired
    /// Unregistering failed; the job is then booted out of launchd.
    case unregisterFailed(String)
    case bootedOut(Bool)
}

extension RightKitLoginItem {
    /// Removes the launch agent `label` an earlier build registered. Does nothing when it is not
    /// registered. `environment` and `note` may run off the main thread.
    @MainActor
    public static func retireAgent(
        label: String, environment: @escaping @Sendable () -> [String: String],
        note: @escaping @Sendable (RightKitRetiredAgentEvent) -> Void
    ) {
        let agent = RightKitLoginItem(kind: .agent(plistName: "\(label).plist"))
        let before = agent.status
        guard before == .enabled || before == .requiresApproval else { return }
        guard let failure = (try? agent.setEnabled(false, reportsUnlessUnregistered: true))?.error else {
            note(.retired)
            return
        }
        note(.unregisterFailed(failure))
        Task.detached(priority: .utility) {
            note(.bootedOut(RightKitLaunchAgent().bootOut(label: label, environment: environment())))
        }
    }
}

/// Follows a login item that waits for the person's approval until it is settled.
@MainActor
public final class RightKitLoginItemWatch {
    private let read: @Sendable () -> RightKitLoginItemStatus
    private let lasting: TimeInterval
    private let loop: RightKitPollLoop

    public convenience init(_ item: RightKitLoginItem, every interval: TimeInterval = 3, lasting: TimeInterval = 600) {
        self.init(every: interval, lasting: lasting, read: { item.status })
    }

    init(every interval: TimeInterval, lasting: TimeInterval, read: @escaping @Sendable () -> RightKitLoginItemStatus) {
        self.read = read
        self.lasting = lasting
        loop = RightKitPollLoop(every: interval, tolerance: 0)
    }

    /// Reads the status off the main thread and hands on each reading, the last one included.
    public func start(_ seen: @escaping @MainActor (RightKitLoginItemStatus) -> Void) {
        let until = Date().addingTimeInterval(lasting)
        loop.stop()
        loop.start { [weak self] in
            self?.loop.run { [weak self] in
                guard let read = self?.read else { return }
                let status = await Task.detached(priority: .utility) { read() }.value
                seen(status)
                if status != .requiresApproval || Date() > until { self?.loop.stop() }
            }
        }
    }

    public func stop() { loop.stop() }
}

extension RightKitPermissionProbes {
    /// Asks for consent to automate `bundleIdentifier`, launching it in the background first when it
    /// is not running. Throws when it cannot be launched.
    @MainActor
    public static func requestAutomation(bundleIdentifier: String) async throws -> RightKitPermissionStatus {
        if NSRunningApplication.runningApplications(withBundleIdentifier: bundleIdentifier).isEmpty,
           let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundleIdentifier) {
            let configuration = NSWorkspace.OpenConfiguration()
            configuration.activates = false
            _ = try await NSWorkspace.shared.openApplication(at: url, configuration: configuration)
        }
        return await Task.detached(priority: .userInitiated) {
            automation(bundleIdentifier: bundleIdentifier, ask: true)
        }.value
    }
}
#endif
