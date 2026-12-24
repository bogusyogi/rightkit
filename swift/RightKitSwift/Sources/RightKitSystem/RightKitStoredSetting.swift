#if canImport(Combine)
import Combine
import Foundation

/// A published setting kept in user defaults: read and checked once when its owner is made, written back
/// on every change. `$setting` publishes as `@Published` does, with the new value just before it is set.
/// The owner is a class with at least one `@Published` property, which keeps its `objectWillChange` alive.
@propertyWrapper
public struct RightKitStoredSetting<Value> {
    private let key: String
    private let defaults: UserDefaults
    private let allowed: (Value) -> Value
    private let encode: (Value) -> Any?
    private var value: Value
    private let changes: CurrentValueSubject<Value, Never>

    /// - Parameters:
    ///   - allowed: the value to keep for a stored or written one, such as a clamp.
    ///   - encode: what goes into the defaults; nil removes the key.
    public init(_ key: String, in defaults: UserDefaults = .standard, allowed: @escaping (Value) -> Value = { $0 },
                read: (UserDefaults, String) -> Value, encode: @escaping (Value) -> Any?) {
        self.key = key
        self.defaults = defaults
        self.allowed = allowed
        self.encode = encode
        value = allowed(read(defaults, key))
        changes = CurrentValueSubject(value)
    }

    @available(*, unavailable, message: "A stored setting is a property of an ObservableObject class")
    public var wrappedValue: Value {
        get { fatalError() }
        set { fatalError() }
    }

    public var projectedValue: AnyPublisher<Value, Never> { changes.eraseToAnyPublisher() }

    public static subscript<Owner: ObservableObject>(
        _enclosingInstance owner: Owner,
        wrapped wrapped: ReferenceWritableKeyPath<Owner, Value>,
        storage storage: ReferenceWritableKeyPath<Owner, Self>
    ) -> Value where Owner.ObjectWillChangePublisher == ObservableObjectPublisher {
        get { owner[keyPath: storage].value }
        set {
            let setting = owner[keyPath: storage]
            let next = setting.allowed(newValue)
            owner.objectWillChange.send()
            setting.changes.send(next)
            owner[keyPath: storage].value = next
            setting.defaults.set(setting.encode(next), forKey: setting.key)
        }
    }
}

extension RightKitStoredSetting where Value: Comparable {
    /// A number clamped into `range`, both when read and when written.
    public init(_ key: String, _ fallback: Value, _ range: ClosedRange<Value>, in defaults: UserDefaults = .standard) {
        self.init(key, in: defaults, allowed: { min(max($0, range.lowerBound), range.upperBound) },
                  read: { $0.object(forKey: $1) as? Value ?? fallback }, encode: { $0 })
    }

    /// A number clamped into `range` when read; a written one is kept as it is.
    public init(_ key: String, _ fallback: Value, readWithin range: ClosedRange<Value>,
                in defaults: UserDefaults = .standard) {
        self.init(key, in: defaults, read: {
            min(max($0.object(forKey: $1) as? Value ?? fallback, range.lowerBound), range.upperBound)
        }, encode: { $0 })
    }
}

extension RightKitStoredSetting where Value: RawRepresentable, Value.RawValue == String {
    public init(_ key: String, _ fallback: Value, in defaults: UserDefaults = .standard) {
        self.init(key, in: defaults, read: { $0.string(forKey: $1).flatMap(Value.init(rawValue:)) ?? fallback },
                  encode: { $0.rawValue })
    }
}

extension RightKitStoredSetting where Value == Bool {
    /// Off until it is stored.
    public init(_ key: String, in defaults: UserDefaults = .standard) {
        self.init(key, in: defaults, read: { $0.bool(forKey: $1) }, encode: { $0 })
    }

    public init(_ key: String, _ fallback: Bool, in defaults: UserDefaults = .standard) {
        self.init(key, in: defaults, read: { $0.object(forKey: $1) as? Bool ?? fallback }, encode: { $0 })
    }
}

extension RightKitStoredSetting where Value == Double {
    public init(_ key: String, _ fallback: Double, in defaults: UserDefaults = .standard) {
        self.init(key, in: defaults, read: { $0.object(forKey: $1) as? Double ?? fallback }, encode: { $0 })
    }
}

extension RightKitStoredSetting where Value == String {
    /// `choices` limits what is read; a stored text outside it reads as `fallback`.
    public init(_ key: String, _ fallback: String, oneOf choices: [String]? = nil,
                in defaults: UserDefaults = .standard) {
        self.init(key, in: defaults, read: { store, key in
            guard let text = store.string(forKey: key), choices?.contains(text) ?? true else { return fallback }
            return text
        }, encode: { $0 })
    }
}

extension RightKitStoredSetting where Value == String? {
    public init(_ key: String, in defaults: UserDefaults = .standard) {
        self.init(key, in: defaults, read: { $0.string(forKey: $1) }, encode: { $0 })
    }
}

extension RightKitStoredSetting where Value == [String] {
    public init(_ key: String, _ fallback: [String], in defaults: UserDefaults = .standard) {
        self.init(key, in: defaults, read: { $0.stringArray(forKey: $1) ?? fallback }, encode: { $0 })
    }
}

extension RightKitStoredSetting where Value == [String: String] {
    public init(_ key: String, in defaults: UserDefaults = .standard) {
        self.init(key, in: defaults, read: { $0.dictionary(forKey: $1) as? [String: String] ?? [:] }, encode: { $0 })
    }
}

extension RightKitStoredSetting where Value == Set<String> {
    /// `current` replaces what is stored, for an owner that works the first value out itself.
    public init(_ key: String, current: Set<String>? = nil, in defaults: UserDefaults = .standard) {
        self.init(key, in: defaults, read: { current ?? Set($0.stringArray(forKey: $1) ?? []) }, encode: { Array($0) })
    }
}
#endif
