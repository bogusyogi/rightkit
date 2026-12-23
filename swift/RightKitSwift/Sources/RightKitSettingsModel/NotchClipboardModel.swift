import Foundation
import Observation
import RightKitEngineClient
import RightKitHub

/// The clipboard switches of a notch: read from its state, set through its commands.
@MainActor
@Observable
public final class NotchClipboardModel {
    private let notch: any HubNotchBridge
    public private(set) var settings: [String: SettingsJSON]?
    public private(set) var error: String?

    public init(notch: any HubNotchBridge) {
        self.notch = notch
    }

    public func run() async {
        await load()
        for await data in notch.stateUpdates() {
            if Task.isCancelled { break }
            settings = SettingsNotchState.settings(from: data)
        }
    }

    public func load() async {
        if let data = await notch.state() {
            settings = SettingsNotchState.settings(from: data)
        } else {
            settings = nil
        }
    }

    public func flag(_ key: String) -> Bool { SettingsValues.flag(settings, key) }

    public func has(_ key: String) -> Bool { SettingsValues.has(settings, key) }

    public func text(_ key: String) -> String? { SettingsValues.text(settings, key) }

    public func set(_ key: String, _ value: Bool) async {
        let body = SettingsValues.setFlagCommand(key, value)
        do {
            try await notch.command(try JSONEncoder().encode(body))
            error = nil
            await load()
        } catch {
            self.error = EngineWire.describe(error)
        }
    }
}
