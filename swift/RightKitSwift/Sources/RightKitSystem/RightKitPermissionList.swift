#if os(macOS)
import Combine
import Foundation

/// What a permission row is about, which decides how its status is read and what asking for it does.
public enum RightKitPermissionKind: Sendable {
    /// The list's helper login item. `enable` answers why it could not be enabled.
    case helper(enable: @MainActor @Sendable () -> String?)
    case accessibility
    case screenRecording
    /// A grant of a separate engine process, which the engine reads and asks for itself.
    case engine(grant: String, pane: RightKitPrivacyPane)
    /// `reveal` is the app shown in Finder so it can be dragged into the list.
    case fullDiskAccess(home: URL, reveal: URL)
    case appExtension(identifier: String)
    /// `granted`, `blocked` or nothing known yet, as the sharing service sees it.
    case localNetwork(state: String?)
    case notifications
    /// Start at login. `refusal` answers why this copy may not; `changed` hears the state afterwards.
    case login(refusal: @MainActor @Sendable () -> String?, changed: @MainActor @Sendable (Bool) -> Void)
}

/// A host's row: its words and the features that need the grant now.
public struct RightKitPermissionRow: Sendable {
    let id: String
    let title: String
    let why: String
    let whyMissing: String?
    let kind: RightKitPermissionKind
    let needs: [String]
    let requiredWhenNeeded: Bool

    /// `whyMissing` replaces `why` while the engine does not answer, or the extension is not registered.
    public init(
        id: String, title: String, why: String, whyMissing: String? = nil, kind: RightKitPermissionKind,
        needs: [String], requiredWhenNeeded: Bool = false
    ) {
        self.id = id
        self.title = title
        self.why = why
        self.whyMissing = whyMissing
        self.kind = kind
        self.needs = needs
        self.requiredWhenNeeded = requiredWhenNeeded
    }

    /// The statuses that ask another process and may take seconds.
    fileprivate func slowStatus() -> RightKitPermissionStatus? {
        switch kind {
        case .fullDiskAccess(let home, _): RightKitPermissionProbes.fullDiskAccess(home: home)
        case .appExtension(let identifier): RightKitPermissionProbes.extensionStatus(identifier: identifier, timeout: 3)
        default: nil
        }
    }
}

public struct RightKitPermissionEntry: Equatable, Sendable {
    public let id: String
    public let title: String
    public let why: String
    public let status: RightKitPermissionStatus
    public let required: Bool
    public let needs: [String]

    /// The entry as JSON values, for a state file.
    public var snapshot: [String: Any] {
        ["id": id, "title": title, "why": why,
         "status": status.rawValue, "required": required, "needs": needs]
    }
}

/// The host's permissions with their present status: reads them off the main thread, one pass at a time,
/// and asks for one through its system prompt or its place in System Settings.
@MainActor
public final class RightKitPermissionList {
    private struct Quick: Sendable {
        let helper: RightKitPermissionStatus
        let accessibility: Bool
        let screenRecording: Bool
        let login: RightKitPermissionStatus
    }

    public private(set) var entries: [RightKitPermissionEntry] = []
    public private(set) var errors: [String: String] = [:]
    public var onChange: (() -> Void)?

    private let helper: RightKitLoginItem
    private let rows: () -> [RightKitPermissionRow]
    private let engine: @MainActor (String, [String: Any]) async -> [String: Any]?
    private var engineGrants: [String: RightKitPermissionStatus]?
    private var refreshing = false
    private var refreshAgain = false
    private var grantSwitches: [AnyCancellable] = []

    /// `engine` answers `screen.permissions.status` and `screen.permissions.request` with
    /// `{"grants": [{"id", "status"}]}`, or nil when it does not run.
    public init(
        helper: RightKitLoginItem, rows: @escaping () -> [RightKitPermissionRow],
        engine: @escaping @MainActor (String, [String: Any]) async -> [String: Any]?
    ) {
        self.helper = helper
        self.rows = rows
        self.engine = engine
    }

    public var missingRequired: Bool { entries.contains { $0.required && $0.status != .granted } }

    /// A call during a pass adds one more pass.
    public func refresh() {
        guard !refreshing else { refreshAgain = true; return }
        refreshing = true
        Task {
            await pass()
            refreshing = false
            if refreshAgain {
                refreshAgain = false
                refresh()
            }
        }
    }

    private func pass() async {
        let quick = await Task.detached(priority: .utility) { [helper] in
            Quick(helper: RightKitPermissionProbes.status(of: helper.status),
                  accessibility: RightKitPermissionProbes.accessibility() == .granted,
                  screenRecording: RightKitPermissionProbes.screenRecording() == .granted,
                  login: RightKitLoginItem.status)
        }.value
        let rows = rows()
        update(rows.map { entry($0, quick, slow: [:]) })
        var slow = await Task.detached(priority: .utility) {
            var found: [String: RightKitPermissionStatus] = [:]
            for row in rows { found[row.id] = row.slowStatus() }
            return found
        }.value
        engineGrants = await grants("screen.permissions.status", ["x": 0])
        let notifications = await RightKitPermissionProbes.notifications()
        for row in rows { if case .notifications = row.kind { slow[row.id] = notifications } }
        update(rows.map { entry($0, quick, slow: slow) })
    }

    private func entry(
        _ row: RightKitPermissionRow, _ quick: Quick, slow: [String: RightKitPermissionStatus]
    ) -> RightKitPermissionEntry {
        let known = slow[row.id] ?? entries.first { $0.id == row.id }?.status ?? .unknown
        let missing: RightKitPermissionStatus = row.needs.isEmpty ? .off : .needsApproval
        var why = row.why
        var required = row.requiredWhenNeeded && !row.needs.isEmpty
        let status: RightKitPermissionStatus
        switch row.kind {
        case .helper:
            status = quick.helper
            required = status == .granted || status == .needsApproval
        case .accessibility:
            status = quick.accessibility ? .granted : missing
        case .screenRecording:
            status = quick.screenRecording ? .granted : missing
        case .engine(let grant, _):
            let read = engineGrants?[grant] ?? .unknown
            status = read == .needsApproval && row.needs.isEmpty ? .off : read
            if engineGrants == nil, let gone = row.whyMissing { why = gone }
        case .fullDiskAccess, .notifications:
            status = known
        case .appExtension:
            status = known
            if slow[row.id] == .unknown, let gone = row.whyMissing { why = gone }
        case .localNetwork(let state):
            status = row.needs.isEmpty ? .off
                : state == "granted" ? .granted : state == "blocked" ? .needsApproval : .unknown
        case .login:
            status = quick.login
        }
        return RightKitPermissionEntry(
            id: row.id, title: row.title, why: why, status: status, required: required, needs: row.needs)
    }

    private func update(_ rows: [RightKitPermissionEntry]) {
        let previousErrors = errors
        for row in rows where row.status == .granted { errors.removeValue(forKey: row.id) }
        guard entries != rows || errors != previousErrors else { return }
        entries = rows
        onChange?()
    }

    public func request(_ id: String) {
        guard let entry = entries.first(where: { $0.id == id }), let row = rows().first(where: { $0.id == id })
        else { return }
        errors.removeValue(forKey: id)
        switch row.kind {
        case .helper(let enable):
            errors[id] = enable()
            RightKitLoginItem.openSystemSettings()
        case .accessibility:
            RightKitPermissionProbes.requestAccessibility()
            RightKitPermissionProbes.open(.accessibility)
        case .screenRecording:
            RightKitPermissionProbes.requestScreenRecording()
            RightKitPermissionProbes.open(.screenRecording)
        case .engine(let grant, let pane):
            Task { await requestEngineGrant(grant, pane: pane, row: row) }
        case .localNetwork:
            RightKitPermissionProbes.open(.localNetwork)
        case .notifications:
            if entry.status == .off {
                Task {
                    await RightKitBanners.requestAuthorizationIfNeeded()
                    refresh()
                }
            } else { RightKitBanners.openNotificationSettings() }
        case .fullDiskAccess(_, let reveal):
            RightKitPermissionProbes.open(.fullDiskAccess)
            RightKitPermissionProbes.reveal(reveal)
        case .appExtension(let identifier):
            Task {
                let status = await Task.detached(priority: .userInitiated) {
                    RightKitPermissionProbes.enableExtension(identifier: identifier)
                    return RightKitPermissionProbes.extensionStatus(identifier: identifier, timeout: 3)
                }.value
                if status != .granted { RightKitPermissionProbes.openExtensionsPane() }
                refresh()
            }
        case .login(let refusal, let changed):
            if let refused = refusal() {
                errors[id] = refused
                break
            }
            do { try RightKitLoginItem.register() } catch {
                if RightKitLoginItem.status != .granted && RightKitLoginItem.status != .needsApproval {
                    errors[id] = error.localizedDescription
                }
            }
            changed(RightKitLoginItem.isEnabled)
            if RightKitLoginItem.status == .needsApproval { RightKitLoginItem.openSystemSettings() }
        }
        refresh()
        onChange?()
    }

    /// Asks for the missing engine grants each time one of `switches` turns on; a present value does not count.
    public func requestEngineGrants<Switch: Publisher>(whenTurnedOn switches: [Switch])
    where Switch.Output == Bool, Switch.Failure == Never {
        grantSwitches = switches.map {
            $0.dropFirst().removeDuplicates().filter { $0 }.sink { [weak self] _ in
                Task { @MainActor in self?.requestMissingEngineGrants() }
            }
        }
    }

    /// Asks for every engine grant that is not given yet.
    public func requestMissingEngineGrants() {
        Task {
            engineGrants = await grants("screen.permissions.status", ["x": 0])
            for row in rows() {
                if case .engine(let grant, _) = row.kind, engineGrants?[grant] != .granted { request(row.id) }
            }
        }
    }

    private func requestEngineGrant(_ grant: String, pane: RightKitPrivacyPane, row: RightKitPermissionRow) async {
        guard let after = await grants("screen.permissions.request", ["grant": grant]) else {
            errors[row.id] = row.whyMissing
            onChange?()
            return
        }
        engineGrants = after
        if after[grant] != .granted { RightKitPermissionProbes.open(pane) }
        refresh()
        onChange?()
    }

    private func grants(_ method: String, _ params: [String: Any]) async -> [String: RightKitPermissionStatus]? {
        guard let grants = await engine(method, params)?["grants"] as? [[String: Any]] else { return nil }
        var result: [String: RightKitPermissionStatus] = [:]
        for grant in grants {
            guard let id = grant["id"] as? String else { continue }
            result[id] = (grant["status"] as? String).map { $0 == "granted" ? .granted : .needsApproval } ?? .unknown
        }
        return result
    }
}
#endif
