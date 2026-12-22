import Foundation

public struct WatchCaptureMode: Codable, Identifiable, Equatable, Sendable {
    public let id: String
    public let name: String

    public init(id: String, name: String) {
        self.id = id
        self.name = name
    }
}

/// Modes the phone offers & the one chosen on the watch.
public final class WatchCaptureModeStore {
    private let defaults: UserDefaults
    private let modesKey: String
    private let selectedModeKey: String

    public init(defaults: UserDefaults = .standard, keys: WatchCaptureKeys = .init()) {
        self.defaults = defaults
        self.modesKey = keys.availableModes
        self.selectedModeKey = keys.selectedMode
    }

    public var modes: [WatchCaptureMode] {
        guard let data = defaults.data(forKey: modesKey),
              let values = try? JSONDecoder().decode([WatchCaptureMode].self, from: data)
        else { return [] }
        return values
    }

    public var selectedModeID: String? {
        get { defaults.string(forKey: selectedModeKey) }
        set {
            if let newValue, modes.contains(where: { $0.id == newValue }) {
                defaults.set(newValue, forKey: selectedModeKey)
            } else {
                defaults.removeObject(forKey: selectedModeKey)
            }
        }
    }

    public func replaceModes(_ values: [WatchCaptureMode]) {
        let unique = values.reduce(into: [WatchCaptureMode]()) { result, mode in
            guard !mode.id.isEmpty, !mode.name.isEmpty,
                  !result.contains(where: { $0.id == mode.id }) else { return }
            result.append(mode)
        }
        guard let data = try? JSONEncoder().encode(unique) else { return }
        defaults.set(data, forKey: modesKey)

        if let selectedModeID, !unique.contains(where: { $0.id == selectedModeID }) {
            defaults.removeObject(forKey: selectedModeKey)
        }
    }

    public func replaceModes(from payload: [String: Any]) {
        guard let rawModes = payload["modes"] as? [[String: String]] else { return }
        replaceModes(rawModes.compactMap { raw in
            guard let id = raw["id"], let name = raw["name"] else { return nil }
            return WatchCaptureMode(id: id, name: name)
        })
    }
}
