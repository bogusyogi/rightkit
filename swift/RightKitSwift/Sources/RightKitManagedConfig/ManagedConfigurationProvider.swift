import Foundation
#if os(iOS)
@preconcurrency import ManagedApp
#endif
import Observation
import os

@MainActor
@Observable
public final class ManagedConfigurationProvider {
    public static let legacyChannelKey = "com.apple.configuration.managed"

    public private(set) var presets: [ManagedConnectionPreset] = []
    public private(set) var hasManagedConfiguration = false

    private let defaults: UserDefaults
    private var declarativePresets: [ManagedConnectionPreset] = []
    private var legacyPresets: [ManagedConnectionPreset] = []
    private let observations = OSAllocatedUnfairLock<[Task<Void, Never>]>(initialState: [])

    public init(
        defaults: UserDefaults = .standard,
        declarativeUpdates: AsyncStream<ManagedConfigurationPayload?>? = nil
    ) {
        self.defaults = defaults
        reload()
        if let declarativeUpdates {
            observeDeclarativeUpdates(declarativeUpdates)
        } else {
            observeManagedAppConfiguration()
        }
        track(Task { @MainActor [weak self] in
            // Notification is not Sendable: drop it before it reaches the main actor.
            let changes = NotificationCenter.default.notifications(
                named: UserDefaults.didChangeNotification,
                object: defaults
            ).map { _ in () }
            for await _ in changes {
                guard !Task.isCancelled else { return }
                self?.reload()
            }
        })
    }

    deinit {
        observations.withLock { tasks in
            for task in tasks { task.cancel() }
        }
    }

    private func track(_ task: Task<Void, Never>) {
        observations.withLock { $0.append(task) }
    }

    public func reload() {
        legacyPresets = Self.readPayload(defaults: defaults, key: Self.legacyChannelKey)
        republish()
    }

    // ManagedApp exists on iOS 18.4 and later; elsewhere only the legacy defaults channel is read.
    private func observeManagedAppConfiguration() {
        #if os(iOS)
        guard #available(iOS 18.4, *) else { return }
        track(Task { @MainActor [weak self] in
            let provider = ManagedAppConfigurationProvider()
            let updates = await provider.configurations(ManagedConfigurationPayload.self)
            for await payload in updates {
                guard !Task.isCancelled else { return }
                self?.replaceDeclarativePresets(payload?.presets ?? [])
            }
        })
        #endif
    }

    private func observeDeclarativeUpdates(_ updates: AsyncStream<ManagedConfigurationPayload?>) {
        track(Task { @MainActor [weak self] in
            for await payload in updates {
                guard !Task.isCancelled else { return }
                self?.replaceDeclarativePresets(payload?.presets ?? [])
            }
        })
    }

    private func replaceDeclarativePresets(_ values: [ManagedConnectionPreset]) {
        declarativePresets = values
        republish()
    }

    private func republish() {
        let merged = declarativePresets + legacyPresets
        presets = ManagedConfigurationValidator.validateAndDedup(merged)
        hasManagedConfiguration = !declarativePresets.isEmpty || !legacyPresets.isEmpty
    }

    public func preset(kind: ManagedConnectionPreset.Kind, host: String) -> ManagedConnectionPreset? {
        let id = ManagedConnectionPreset.identity(kind: kind, endpoint: "https://\(host)")
        return presets.first { $0.id == id }
    }

    private static func readPayload(defaults: UserDefaults, key: String) -> [ManagedConnectionPreset] {
        guard let raw = defaults.object(forKey: key) else { return [] }

        let data: Data?
        switch raw {
        case let value as Data:
            data = value
        case let value as String:
            data = value.data(using: .utf8)
        case let value as [String: Any]:
            data = try? JSONSerialization.data(withJSONObject: value)
        default:
            data = nil
        }

        guard let data,
            let object = try? JSONSerialization.jsonObject(with: data),
            payloadShapeIsSafe(object),
            let payload = try? JSONDecoder().decode(ManagedConfigurationPayload.self, from: data)
        else {
            return []
        }
        return payload.presets
    }

    private static func payloadShapeIsSafe(_ object: Any) -> Bool {
        guard let payload = object as? [String: Any],
            Set(payload.keys) == ["presets"],
            let rawPresets = payload["presets"] as? [Any]
        else { return false }

        let permittedPresetKeys: Set<String> = [
            "kind", "displayName", "endpoint", "secretSlotKind", "secretSlotID"
        ]
        return rawPresets.allSatisfy { rawPreset in
            guard let preset = rawPreset as? [String: Any] else { return false }
            return Set(preset.keys).isSubset(of: permittedPresetKeys)
        }
    }
}
