import Foundation
import Observation
import RightKitEngineClient
import RightKitHub

/// Which of the page's services a settings page loads and polls.
public enum SettingsPageRole: Sendable {
    case general, permissions, other
}

/// What a settings row needs the notch to publish before it shows.
public enum SettingsRowNeed: Sendable {
    case value, options, number
}

/// The state of one settings page over a notch bridge. `Kind` names the host's page and
/// `Context` is what its catalog is built from.
@MainActor
@Observable
public final class SettingsNotchPageModel<Kind: Sendable, Context: Equatable & Sendable> {
    public let kind: Kind
    private let role: SettingsPageRole
    private let notch: any HubNotchBridge
    public let kit: HubSettingsModel
    public let share: SettingsShareModel
    public let permissions: SettingsPermissionsModel
    public let secureBox: SecureBoxModel
    public let claudeMove: SettingsClaudeMoveModel
    private let makeContext: @MainActor (SettingsNotchState?) -> Context
    private let lookup: @MainActor (Context) -> [String: HubSetting]

    public private(set) var state: SettingsNotchState?
    public private(set) var catalog: [String: HubSetting]
    public private(set) var context: Context
    public var commandError: String?
    public var query = ""

    public init(
        kind: Kind, role: SettingsPageRole, notch: any HubNotchBridge,
        kit: HubSettingsModel, share: SettingsShareModel, permissions: SettingsPermissionsModel,
        secureBox: SecureBoxModel, claudeMove: SettingsClaudeMoveModel,
        context makeContext: @escaping @MainActor (SettingsNotchState?) -> Context,
        lookup: @escaping @MainActor (Context) -> [String: HubSetting]
    ) {
        self.kind = kind
        self.role = role
        self.notch = notch
        self.kit = kit
        self.share = share
        self.permissions = permissions
        self.secureBox = secureBox
        self.claudeMove = claudeMove
        self.makeContext = makeContext
        self.lookup = lookup
        let initial = makeContext(nil)
        context = initial
        catalog = lookup(initial)
    }

    public func prepare() async {
        await refreshState()
        await kit.start()
        switch role {
        case .general:
            await share.load()
        case .permissions:
            if isWindows {
                await permissions.loadWindows()
                await share.load()
            } else {
                await permissions.loadFDA()
            }
        case .other:
            break
        }
    }

    public func run() async {
        await refreshState()
        await withTaskGroup(of: Void.self) { group in
            group.addTask { await self.runKit() }
            group.addTask { await self.followState() }
            group.addTask { await self.pollState() }
            switch self.role {
            case .general:
                group.addTask { await self.share.poll() }
            case .permissions:
                let windows = self.isWindows
                group.addTask { await self.permissions.poll(windows: windows) }
                if windows {
                    group.addTask { await self.share.poll() }
                }
            case .other:
                break
            }
        }
    }

    private func runKit() async { await kit.start() }

    private func followState() async {
        for await data in notch.stateUpdates() {
            if Task.isCancelled { break }
            apply(data)
        }
    }

    private func pollState() async {
        while !Task.isCancelled {
            try? await Task.sleep(for: .seconds(3))
            if Task.isCancelled { break }
            await refreshState()
        }
    }

    public func refreshState() async {
        guard let data = await notch.state() else { return }
        apply(data)
    }

    private func apply(_ data: Data) {
        guard let next = SettingsNotchState.decode(data) else { return }
        if next != state { state = next }
        secureBox.ownerCheckMode = next.settings["ownerCheck"]?.stringValue ?? "both"
        let nextContext = makeContext(next)
        if nextContext != context {
            context = nextContext
            catalog = lookup(nextContext)
        }
    }

    public var isWindows: Bool { state?.isWindows ?? SettingsPlatform.isWindows }

    public var settings: [String: SettingsJSON] { state?.settings ?? [:] }

    public func has(_ key: String) -> Bool { settings[key] != nil }

    public func bool(_ key: String) -> Bool { settings[key]?.boolValue ?? false }

    public func text(_ key: String) -> String { settings[key]?.stringValue ?? "" }

    public func number(_ key: String) -> Double? { settings[key]?.numberValue }

    public func list(_ key: String) -> [String] { settings[key]?.stringList ?? [] }

    public func options(_ key: String) -> [String] { state?.options[key] ?? [] }

    public func setting(_ key: String) -> HubSetting? { catalog[key] }

    /// The setting of a key the notch publishes with what its row needs; nil hides the row.
    public func setting(_ key: String, publishing need: SettingsRowNeed) -> HubSetting? {
        let published =
            switch need {
            case .value: has(key)
            case .options: !options(key).isEmpty
            case .number: number(key) != nil
            }
        return published ? catalog[key] : nil
    }

    /// The ids of a list setting that are offered and chosen. A notch that publishes no choice gets
    /// the defaults, and one that publishes no offer is offered everything.
    public func offeredChoice(
        _ all: [String], defaults: [String], chosenKey: String, offeredKey: String
    ) -> (offered: [String], chosen: [String]) {
        let offered = SettingsValues.stringArray(settings, offeredKey)
        return (all.filter { offered?.contains($0) ?? true }, has(chosenKey) ? list(chosenKey) : defaults)
    }

    /// Asks for a permission: Full Disk Access through the engine, any other through the notch.
    public func request(_ permission: SettingsPermission, command: String) async {
        if permission.isFullDiskAccess {
            await permissions.requestFDA()
        } else {
            await send(command, ["id": .string(permission.id)])
        }
    }

    public func send(_ command: String, _ args: [String: SettingsJSON] = [:]) async {
        var body = args
        body["command"] = .string(command)
        do {
            try await notch.command(try JSONEncoder().encode(body))
            commandError = nil
        } catch {
            commandError = SettingsFormat.describe(error)
        }
    }

    public func setValue(_ key: String, _ value: SettingsJSON) async {
        state?.settings[key] = value
        await send("set", ["key": .string(key), "value": value])
    }

    public func setGauge(_ id: String, on: Bool) async {
        if let index = state?.gauges.firstIndex(where: { $0.id == id }) {
            state?.gauges[index].connected = on
        }
        await send("connect", ["provider": .string(id), "value": .bool(on)])
    }

    public func setGaugeOrder(_ ids: [String]) async {
        if let gauges = state?.gauges {
            for (rank, id) in ids.enumerated() {
                if let index = gauges.firstIndex(where: { $0.id == id }) { state?.gauges[index].order = rank }
            }
        }
        await send("order", ["value": SettingsJSON.strings(ids)])
    }

    public func setOrder(_ ids: [String]) async {
        state?.providerOrder = ids
        await send("order", ["value": SettingsJSON.strings(ids)])
    }
}
