import Foundation

/// Typed read and write of one setting on a host object, for a host that exposes its settings by
/// name to another process. A write answers whether the value is now what was asked for: a value of
/// the wrong type, or one the host refused to keep, is false.
public struct RightKitSettingAccess<Owner: AnyObject> {
    public let get: (Owner) -> Any
    public let set: (Owner, Any?) -> Bool
    /// The allowed strings, for a setting that is a choice.
    public let options: [String]?

    public init(get: @escaping (Owner) -> Any, set: @escaping (Owner, Any?) -> Bool, options: [String]? = nil) {
        self.get = get
        self.set = set
        self.options = options
    }

    private static func unique(_ values: [String]) -> [String] {
        var seen = Set<String>()
        return values.filter { seen.insert($0).inserted }
    }

    public static func bool(_ path: ReferenceWritableKeyPath<Owner, Bool>) -> Self {
        Self(get: { $0[keyPath: path] }, set: { owner, value in
            guard let wanted = value as? Bool else { return false }
            owner[keyPath: path] = wanted
            return owner[keyPath: path] == wanted
        })
    }

    public static func number(_ path: ReferenceWritableKeyPath<Owner, Double>) -> Self {
        Self(get: { $0[keyPath: path] }, set: { owner, value in
            guard let wanted = value as? NSNumber else { return false }
            owner[keyPath: path] = wanted.doubleValue
            return owner[keyPath: path] == wanted.doubleValue
        })
    }

    /// A whole number, clamped into `range` before it is written.
    public static func count(_ path: ReferenceWritableKeyPath<Owner, Int>, _ range: ClosedRange<Int>) -> Self {
        Self(get: { $0[keyPath: path] }, set: { owner, value in
            guard let number = value as? NSNumber else { return false }
            let clamped = min(range.upperBound, max(range.lowerBound, number.intValue))
            owner[keyPath: path] = clamped
            return owner[keyPath: path] == clamped
        })
    }

    public static func text(_ path: ReferenceWritableKeyPath<Owner, String>) -> Self {
        Self(get: { $0[keyPath: path] }, set: { owner, value in
            guard let wanted = value as? String else { return false }
            owner[keyPath: path] = wanted
            return owner[keyPath: path] == wanted
        })
    }

    public static func oneOf(_ path: ReferenceWritableKeyPath<Owner, String>, _ allowed: [String]) -> Self {
        Self(get: { $0[keyPath: path] }, set: { owner, value in
            guard let wanted = value as? String, allowed.contains(wanted) else { return false }
            owner[keyPath: path] = wanted
            return owner[keyPath: path] == wanted
        }, options: allowed)
    }

    /// Like ``oneOf(_:_:)``, and "" or null clears it.
    public static func oneOfOrNone(_ path: ReferenceWritableKeyPath<Owner, String>, _ allowed: [String]) -> Self {
        let one = oneOf(path, allowed + [""])
        return Self(get: one.get, set: { one.set($0, $1 is NSNull ? "" : $1) }, options: allowed)
    }

    /// Either `fallback` or one id, for a host that keeps it as an optional: writing `fallback` chooses nil.
    public static func idOr(
        _ fallback: String, get chosen: @escaping (Owner) -> String?, set choose: @escaping (Owner, String?) -> Void
    ) -> Self {
        Self(get: { chosen($0) ?? fallback }, set: { owner, value in
            guard let id = value as? String else { return false }
            choose(owner, id == fallback ? nil : id)
            return true
        })
    }

    public static func choice<Choice: RawRepresentable & CaseIterable>(
        _ path: ReferenceWritableKeyPath<Owner, Choice>
    ) -> Self where Choice.RawValue == String {
        Self(get: { $0[keyPath: path].rawValue }, set: { owner, value in
            guard let raw = value as? String, let wanted = Choice(rawValue: raw) else { return false }
            owner[keyPath: path] = wanted
            return owner[keyPath: path].rawValue == raw
        }, options: Choice.allCases.map(\.rawValue))
    }

    /// Repeats are dropped, keeping the first of each.
    public static func stringList(_ path: ReferenceWritableKeyPath<Owner, [String]>) -> Self {
        Self(get: { $0[keyPath: path] }, set: { owner, value in
            guard let list = value as? [String] else { return false }
            let wanted = unique(list)
            owner[keyPath: path] = wanted
            return owner[keyPath: path] == wanted
        })
    }

    public static func stringMap(_ path: ReferenceWritableKeyPath<Owner, [String: String]>) -> Self {
        Self(get: { $0[keyPath: path] }, set: { owner, value in
            guard let wanted = value as? [String: String] else { return false }
            owner[keyPath: path] = wanted
            return owner[keyPath: path] == wanted
        })
    }

    public static func defaultsBool(_ key: String, fallback: Bool, in defaults: UserDefaults = .standard) -> Self {
        Self(get: { _ in defaults.object(forKey: key) as? Bool ?? fallback }, set: { _, value in
            guard let wanted = value as? Bool else { return false }
            defaults.set(wanted, forKey: key)
            return defaults.bool(forKey: key) == wanted
        })
    }

    public static func defaultsStringList(_ key: String, in defaults: UserDefaults = .standard) -> Self {
        Self(get: { _ in defaults.stringArray(forKey: key) ?? [] }, set: { _, value in
            guard let list = value as? [String] else { return false }
            let wanted = unique(list)
            defaults.set(wanted, forKey: key)
            return defaults.stringArray(forKey: key) == wanted
        })
    }

    public static func defaultsChoice(
        _ key: String, fallback: String, _ choices: [String], in defaults: UserDefaults = .standard
    ) -> Self {
        Self(get: { _ in defaults.string(forKey: key).flatMap { choices.contains($0) ? $0 : nil } ?? fallback },
             set: { _, value in
                 guard let wanted = value as? String, choices.contains(wanted) else { return false }
                 defaults.set(wanted, forKey: key)
                 return defaults.string(forKey: key) == wanted
             }, options: choices)
    }

    public static func defaultsCount(
        _ key: String, fallback: Int, _ range: ClosedRange<Int>, in defaults: UserDefaults = .standard
    ) -> Self {
        Self(get: { _ in defaults.object(forKey: key) as? Int ?? fallback }, set: { _, value in
            guard let number = value as? NSNumber else { return false }
            let clamped = min(range.upperBound, max(range.lowerBound, number.intValue))
            defaults.set(clamped, forKey: key)
            return defaults.integer(forKey: key) == clamped
        })
    }
}

public enum RightKitSettingChange {
    /// Whether writing `wanted` over `current` loosens a guarded setting, so the owner must confirm
    /// it. `order` lists the values from strictest to loosest. A list loosens when a held entry is
    /// missing from the new one. Anything that cannot be placed counts as loosening.
    public static func loosens(wanted: Any?, current: Any?, order: [Any]) -> Bool {
        guard let wanted = wanted as? NSObject else { return true }
        let current = current as? NSObject
        if wanted == current { return false }
        if let next = wanted as? [String], let held = current as? [String] { return !Set(held).isSubset(of: next) }
        let place = { (value: NSObject) in order.firstIndex { value.isEqual($0) } }
        guard let next = place(wanted) else { return true }
        guard next > 0 else { return false }
        guard let held = current.flatMap(place) else { return true }
        return next > held
    }

    /// Whether writing `on` for `id` would turn off the only one of `all` that is on.
    public static func turnsOffLast<ID>(_ id: ID, on: Bool, all: [ID], isOn: (ID) -> Bool) -> Bool {
        !on && isOn(id) && all.filter(isOn).count <= 1
    }
}
