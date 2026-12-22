import Foundation

/// A multi-choice preference stored as an array of raw values. Unknown values are dropped, and a missing
/// or empty stored selection reads as `fallback`.
public struct DefaultsSelection<Value: RawRepresentable & Hashable> where Value.RawValue == String {
    public let key: String
    public let fallback: Set<Value>

    public init(key: String, fallback: Set<Value>) {
        self.key = key
        self.fallback = fallback
    }

    public func load(from defaults: UserDefaults = .standard) -> Set<Value> {
        guard let raw = defaults.array(forKey: key) as? [String] else { return fallback }
        let values = Set(raw.compactMap(Value.init(rawValue:)))
        return values.isEmpty ? fallback : values
    }

    public func save(_ values: Set<Value>, to defaults: UserDefaults = .standard) {
        defaults.set(values.map(\.rawValue), forKey: key)
    }
}

/// One-time move from retired defaults keys.
public enum RetiredDefaultsKeys {
    /// Once per `completedKey`: copies the boolean at `oldKey` to `newKey` when `newKey` has no value,
    /// then removes `remove`.
    public static func migrate(
        oldKey: String,
        newKey: String,
        remove: [String],
        completedKey: String,
        defaults: UserDefaults = .standard
    ) {
        guard !defaults.bool(forKey: completedKey) else { return }
        if defaults.object(forKey: oldKey) != nil, defaults.object(forKey: newKey) == nil {
            defaults.set(defaults.bool(forKey: oldKey), forKey: newKey)
        }
        for key in remove { defaults.removeObject(forKey: key) }
        defaults.set(true, forKey: completedKey)
    }
}
