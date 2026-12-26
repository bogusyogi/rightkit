import Foundation
import Observation
import RightKitEngineClient
import RightKitHub

public struct SettingsShareDevice: Decodable, Sendable, Equatable {
    public var fingerprint: String
    public var alias: String?
    public var deviceType: String?
    public var ip: String?
    public var state: String?

    public init(fingerprint: String, alias: String? = nil, deviceType: String? = nil, ip: String? = nil, state: String? = nil) {
        self.fingerprint = fingerprint
        self.alias = alias
        self.deviceType = deviceType
        self.ip = ip
        self.state = state
    }
}

public struct SettingsTrustDevice: Decodable, Sendable, Equatable, Identifiable {
    public var fingerprint: String
    public var label: String?
    public var alias: String?
    public var model: String?
    public var kind: String?
    public var state: String?
    public var present: Bool?
    public var verified: Bool?
    public var proof: String?
    public var firstSeenMs: Double?
    public var lastSeenMs: Double?
    public var refused: Int?

    public var id: String { fingerprint }
    /// The stored answer for this device; asking when none is stored.
    public var trustState: String { state ?? "ask" }

    public init(fingerprint: String) {
        self.fingerprint = fingerprint
    }
}

public struct SettingsTrust: Decodable, Sendable, Equatable {
    public var defaultState: String?
    public var devices: [SettingsTrustDevice]?

    /// What a device gets the first time it is seen; asking when none is stored.
    public var newDeviceState: String { defaultState ?? "ask" }

    public init(defaultState: String? = nil, devices: [SettingsTrustDevice]? = nil) {
        self.defaultState = defaultState
        self.devices = devices
    }
}

public struct SettingsChatLink: Decodable, Sendable, Equatable {
    public var device: String
    public var ssh: String?
    public var chats: Int?
    public var error: String?
    public var lastOkMs: Double?
    public var lastErrorMs: Double?

    public init(device: String) {
        self.device = device
    }
}

public struct SettingsChatActivity: Decodable, Sendable, Equatable {
    public var sentMs: Double?
    public var receivedMs: Double?
    public var lastOutcome: String?

    public init() {}
}

public struct SettingsChatRow: Decodable, Sendable, Equatable {
    public var name: String
    public var kind: String
    public var status: String?
    public var device: String?
    public var local: Bool?
    public var cwd: String?
    public var updatedMs: Double?
    public var liveness: String?
    public var unread: Int?
    public var evicted: Int?

    public init(name: String, kind: String) {
        self.name = name
        self.kind = kind
    }
}

public struct SettingsChat: Decodable, Sendable, Equatable {
    public var enabled: Bool?
    public var claudeHookDelivery: Bool?
    public var terminalChats: Bool?
    public var chatClaudeProfiles: Bool?
    public var chatMuse: Bool?
    public var stampUserWords: Bool?
    public var codexWakeIdle: Bool?
    public var claudeWakeIdle: Bool?
    public var museWakeIdle: Bool?
    public var chatReceiptNotices: Bool?
    public var chatSocketFallback: Bool?
    public var localChats: Int?
    public var links: [SettingsChatLink]?
    public var activity: SettingsChatActivity?
    public var chats: [SettingsChatRow]?
    public var lastError: String?
    public var device: String?

    public init() {}
}

public struct SettingsShareState: Sendable, Equatable {
    public var running: Bool
    public var error: String?
    public var alias: String?
    public var saveDir: String?
    public var devices: [SettingsShareDevice]
    public var trust: SettingsTrust?
    public var warnings: [String]
    public var localNetwork: String
    public var chat: SettingsChat?

    public init(
        running: Bool = false, error: String? = nil, alias: String? = nil, saveDir: String? = nil,
        devices: [SettingsShareDevice] = [], trust: SettingsTrust? = nil, warnings: [String] = [],
        localNetwork: String = "unknown", chat: SettingsChat? = nil
    ) {
        self.running = running
        self.error = error
        self.alias = alias
        self.saveDir = saveDir
        self.devices = devices
        self.trust = trust
        self.warnings = warnings
        self.localNetwork = localNetwork
        self.chat = chat
    }
}

extension SettingsShareState: Decodable {
    private enum Keys: String, CodingKey {
        case running, error, alias, saveDir, devices, trust, warnings, localNetwork, chat
    }

    private static func field<T: Decodable>(_ container: KeyedDecodingContainer<Keys>, _ key: Keys) -> T? {
        (try? container.decodeIfPresent(T.self, forKey: key)) ?? nil
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: Keys.self)
        running = Self.field(container, .running) ?? false
        error = Self.field(container, .error)
        alias = Self.field(container, .alias)
        saveDir = Self.field(container, .saveDir)
        devices = Self.field(container, .devices) ?? []
        trust = Self.field(container, .trust)
        warnings = Self.field(container, .warnings) ?? []
        localNetwork = Self.field(container, .localNetwork) ?? "unknown"
        chat = Self.field(container, .chat)
    }
}

public struct SettingsChatChange: Decodable, Sendable, Equatable {
    public var target: String
    public var path: String?
    public var action: String?
    public var note: String?

    public init(target: String) {
        self.target = target
    }
}

public struct SettingsChatReport: Decodable, Sendable, Equatable {
    public var dryRun: Bool?
    public var changes: [SettingsChatChange]

    public init(dryRun: Bool? = nil, changes: [SettingsChatChange] = []) {
        self.dryRun = dryRun
        self.changes = changes
    }
}

/// Drives the share and chat settings: reads the share state, follows its events, and sends each
/// change as one engine command.
@MainActor
@Observable
public final class SettingsShareModel {
    private let engine: any EngineClient
    private let events: @Sendable ([String]) -> AsyncStream<EngineEvent>

    public private(set) var share: SettingsShareState?
    public var message: String?
    public private(set) var report: SettingsChatReport?
    public private(set) var installing = false

    /// - Parameter events: the event stream for topics, which reconnects on its own.
    public init(engine: any EngineClient, events: @escaping @Sendable ([String]) -> AsyncStream<EngineEvent>) {
        self.engine = engine
        self.events = events
    }

    public func load() async {
        do {
            share = try await engine.call("share_state", EngineEmpty(), as: SettingsShareState.self, timeout: .seconds(10))
        } catch {
            share = nil
        }
    }

    public func poll() async {
        await withTaskGroup(of: Void.self) { group in
            group.addTask { await self.safetyRead() }
            group.addTask { await self.followEvents() }
        }
    }

    private func safetyRead() async {
        while !Task.isCancelled {
            await load()
            try? await Task.sleep(for: .seconds(3))
        }
    }

    private func followEvents() async {
        for await _ in events(["share-devices"]) {
            if Task.isCancelled { break }
            await load()
        }
    }

    public func run(_ method: String, _ params: some Encodable) async {
        message = nil
        do {
            let body = try JSONEncoder().encode(params)
            _ = try await engine.call(method, params: body, timeout: .seconds(15))
        } catch {
            message = SettingsFormat.describe(error)
        }
        await load()
    }

    public func setChatEnabled(_ on: Bool) async { await run("chat_set_enabled", ["on": on]) }
    public func setClaudeHookDelivery(_ on: Bool) async { await run("chat_set_claude_hook_delivery", ["on": on]) }
    public func setTerminalChats(_ on: Bool) async { await run("chat_set_terminal_chats", ["on": on]) }
    public func setClaudeProfiles(_ on: Bool) async { await run("chat_set_claude_profiles", ["on": on]) }
    public func setMuseChats(_ on: Bool) async { await run("chat_set_muse_chats", ["on": on]) }
    public func setStampUserWords(_ on: Bool) async { await run("chat_set_stamp_user_words", ["on": on]) }
    public func setCodexWakeIdle(_ on: Bool) async { await run("chat_set_codex_wake_idle", ["on": on]) }
    public func setClaudeWakeIdle(_ on: Bool) async { await run("chat_set_claude_wake_idle", ["on": on]) }
    public func setMuseWakeIdle(_ on: Bool) async { await run("chat_set_muse_wake_idle", ["on": on]) }
    public func setReceiptNotices(_ on: Bool) async { await run("chat_set_receipt_notices", ["on": on]) }
    public func setSocketFallback(_ on: Bool) async { await run("chat_set_socket_fallback", ["on": on]) }
    public func setTrust(_ fingerprint: String, _ state: String) async {
        await run("share_trust_set", ["fingerprint": fingerprint, "state": state])
    }
    public func setTrustDefault(_ state: String) async { await run("share_trust_default", ["state": state]) }
    public func setLabel(_ fingerprint: String, _ label: String) async {
        await run("share_trust_label", ["fingerprint": fingerprint, "label": label])
    }
    public func forget(_ fingerprint: String) async { await run("share_trust_forget", ["fingerprint": fingerprint]) }

    public func installSkill() async {
        installing = true
        message = nil
        do {
            report = try await engine.call("chat_install_skill", EngineEmpty(), as: SettingsChatReport.self, timeout: .seconds(60))
        } catch {
            report = nil
            message = SettingsFormat.describe(error)
        }
        installing = false
    }

    public func openLocalNetworkSettings() async {
        do {
            let body = try JSONEncoder().encode(EngineEmpty())
            _ = try await engine.call("open_local_network_settings", params: body, timeout: .seconds(10))
        } catch {
            message = SettingsFormat.describe(error)
        }
    }
}

public struct SettingsStaleService: Decodable, Sendable, Equatable {
    public var service: String
    public var label: String

    public init(service: String, label: String) {
        self.service = service
        self.label = label
    }
}

public struct SettingsStaleApp: Decodable, Sendable, Equatable, Identifiable {
    public var id: String
    public var kind: String
    public var services: [SettingsStaleService]

    public init(id: String, kind: String, services: [SettingsStaleService]) {
        self.id = id
        self.kind = kind
        self.services = services
    }
}

public struct SettingsResetOutcome: Decodable, Sendable, Equatable {
    public var id: String
    public var service: String
    public var ok: Bool
    public var message: String

    public init(id: String, service: String, ok: Bool, message: String) {
        self.id = id
        self.service = service
        self.ok = ok
        self.message = message
    }
}

private struct SettingsResetItem: Encodable, Sendable {
    var id: String
    var services: [String]
}

private struct SettingsResetParams: Encodable, Sendable {
    var items: [SettingsResetItem]
}

private struct SettingsIDParams: Encodable, Sendable {
    var id: String
}

/// Drives the permissions settings: the full-disk-access and Windows permission reads, and the
/// stale-grant scan and reset.
@MainActor
@Observable
public final class SettingsPermissionsModel {
    private let engine: any EngineClient

    public private(set) var fdaStatus: String?
    public private(set) var windowsRows: [SettingsPermission]?
    public private(set) var windowsError: String?
    public var openError: String?

    public private(set) var stale: [SettingsStaleApp]?
    public private(set) var picked: Set<String> = []
    public private(set) var busy = false
    public private(set) var results: [SettingsResetOutcome]?
    public private(set) var staleError: String?

    public init(engine: any EngineClient) {
        self.engine = engine
    }

    public static func key(_ id: String, _ service: String) -> String { "\(id)\u{0}\(service)" }

    public func loadFDA() async {
        do {
            fdaStatus = try await engine.call("fda_status", EngineEmpty(), as: String.self, timeout: .seconds(10))
        } catch {
            fdaStatus = "unknown"
        }
    }

    public func loadWindows() async {
        do {
            windowsRows = try await engine.call("windows_permissions", EngineEmpty(), as: [SettingsPermission].self, timeout: .seconds(10))
            windowsError = nil
        } catch {
            windowsError = SettingsFormat.describe(error)
        }
    }

    public func poll(windows: Bool) async {
        while !Task.isCancelled {
            if windows { await loadWindows() } else { await loadFDA() }
            try? await Task.sleep(for: .seconds(3))
        }
    }

    public func requestFDA() async {
        openError = nil
        do {
            let body = try JSONEncoder().encode(EngineEmpty())
            _ = try await engine.call("fda_request", params: body, timeout: .seconds(10))
        } catch {
            openError = SettingsFormat.describe(error)
        }
    }

    public func openWindowsPermission(_ id: String) async {
        openError = nil
        do {
            let body = try JSONEncoder().encode(SettingsIDParams(id: id))
            _ = try await engine.call("windows_permission_open", params: body, timeout: .seconds(10))
        } catch {
            openError = SettingsFormat.describe(error)
        }
    }

    public func scan() async {
        busy = true
        staleError = nil
        results = nil
        do {
            let found = try await engine.call("tcc_stale_scan", EngineEmpty(), as: [SettingsStaleApp].self, timeout: .seconds(60))
            stale = found
            var next: Set<String> = []
            for app in found where app.kind == "bundle" {
                for service in app.services { next.insert(Self.key(app.id, service.service)) }
            }
            picked = next
        } catch {
            staleError = SettingsFormat.describe(error)
        }
        busy = false
    }

    public func toggle(_ key: String, on: Bool) {
        if on { picked.insert(key) } else { picked.remove(key) }
    }

    public var bundles: [SettingsStaleApp] { (stale ?? []).filter { $0.kind == "bundle" } }
    public var paths: [SettingsStaleApp] { (stale ?? []).filter { $0.kind == "path" } }

    public func clearPicked() async {
        guard let apps = stale else { return }
        var items: [SettingsResetItem] = []
        for app in apps where app.kind == "bundle" {
            let chosen = app.services.filter { picked.contains(Self.key(app.id, $0.service)) }.map { $0.service }
            if !chosen.isEmpty { items.append(SettingsResetItem(id: app.id, services: chosen)) }
        }
        busy = true
        do {
            results = try await engine.call("tcc_reset", SettingsResetParams(items: items), as: [SettingsResetOutcome].self, timeout: .seconds(120))
            stale = nil
        } catch {
            staleError = SettingsFormat.describe(error)
        }
        busy = false
    }
}
