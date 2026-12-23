import Foundation
import RightKitHub

/// A settings store that reads and writes through a notch's state and command channel.
///
/// The host passes its channel as closures, so this module holds no host type. Values are
/// published as the notch's `settings` object; `choiceKeys` are read back as text.
public struct NotchSettingsStore: HubSettingsStore {
    private let readState: @Sendable () async -> Data?
    private let readUpdates: @Sendable () -> AsyncStream<Data>
    private let sendCommand: @Sendable (Data) async throws -> Void
    public let choiceKeys: Set<String>
    public let observes: Bool

    public init(
        state: @escaping @Sendable () async -> Data?,
        stateUpdates: @escaping @Sendable () -> AsyncStream<Data>,
        command: @escaping @Sendable (Data) async throws -> Void,
        choiceKeys: Set<String>,
        observes: Bool = true
    ) {
        self.readState = state
        self.readUpdates = stateUpdates
        self.sendCommand = command
        self.choiceKeys = choiceKeys
        self.observes = observes
    }

    public func get(_ keys: [String]) async throws -> [String: HubSettingValue] {
        guard let data = await readState(), let published = SettingsNotchState.settings(from: data) else {
            return [:]
        }
        var out: [String: HubSettingValue] = [:]
        let wanted = keys.isEmpty ? Array(published.keys) : keys
        for key in wanted {
            guard let value = published[key], let converted = Self.convert(value, asChoice: choiceKeys.contains(key)) else {
                continue
            }
            out[key] = converted
        }
        return out
    }

    public func set(_ key: String, _ value: HubSettingValue) async throws {
        let json: SettingsJSON
        switch value {
        case .bool(let flag): json = .bool(flag)
        case .string(let text): json = .string(text)
        case .number(let number): json = .number(number)
        case .other: json = .null
        }
        let body: [String: SettingsJSON] = ["command": .string("set"), "key": .string(key), "value": json]
        try await sendCommand(try JSONEncoder().encode(body))
    }

    public func observe() -> AsyncStream<[String]> {
        let readState = self.readState
        let readUpdates = self.readUpdates
        let observes = self.observes
        return AsyncStream<[String]> { continuation in
            if !observes {
                continuation.finish()
                return
            }
            let task = Task {
                var previous: [String: SettingsJSON] = [:]
                if let data = await readState(), let first = SettingsNotchState.settings(from: data) {
                    previous = first
                }
                for await data in readUpdates() {
                    if Task.isCancelled { break }
                    guard let next = SettingsNotchState.settings(from: data) else { continue }
                    var changed: [String] = []
                    for key in Set(previous.keys).union(next.keys) where previous[key] != next[key] {
                        changed.append(key)
                    }
                    previous = next
                    if !changed.isEmpty { continuation.yield(changed.sorted()) }
                }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    private static func convert(_ value: SettingsJSON, asChoice: Bool) -> HubSettingValue? {
        switch value {
        case .null: return nil
        case .bool(let flag): return asChoice ? .string(flag ? "true" : "false") : .bool(flag)
        case .number(let number): return asChoice ? .string(SettingsFormat.number(number)) : .number(number)
        case .string(let text): return .string(text)
        case .array, .object: return .other
        }
    }
}
