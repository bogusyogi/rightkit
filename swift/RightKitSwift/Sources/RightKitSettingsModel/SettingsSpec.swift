import Foundation

/// A host's settings manifest as Swift: each key's default, offered choices and number range. The host's generator
/// (`@rightkit/config/settings-manifest`, `hubSwift`) writes the values; the lookups and their rules are here.
public struct SettingsSpec: Sendable, Equatable {
    public var flags: [String: Bool]
    public var numbers: [String: Double]
    public var strings: [String: String]
    /// Defaults that differ on Windows, over `strings`.
    public var windowsStrings: [String: String]
    public var lists: [String: [String]]
    public var choices: [String: [String]]
    public var ranges: [String: ClosedRange<Double>]

    public init(
        flags: [String: Bool] = [:], numbers: [String: Double] = [:], strings: [String: String] = [:],
        windowsStrings: [String: String] = [:], lists: [String: [String]] = [:], choices: [String: [String]] = [:],
        ranges: [String: ClosedRange<Double>] = [:]
    ) {
        self.flags = flags
        self.numbers = numbers
        self.strings = strings
        self.windowsStrings = windowsStrings
        self.lists = lists
        self.choices = choices
        self.ranges = ranges
    }

    public func flag(_ key: String) -> Bool { flags[key] ?? false }

    public func number(_ key: String) -> Double { numbers[key] ?? 0 }

    public func string(_ key: String, windows: Bool = false) -> String {
        (windows ? windowsStrings[key] : nil) ?? strings[key] ?? ""
    }

    public func list(_ key: String) -> [String] { lists[key] ?? [] }

    /// The choices a screen offers for each of `keys`: the declared ones without the empty "not answered" value.
    public func offeredChoices(_ keys: [String]) -> [String: [String]] {
        Dictionary(
            keys.map { ($0, (choices[$0] ?? []).filter { !$0.isEmpty }) },
            uniquingKeysWith: { $1 })
    }

    public func range(_ key: String) -> ClosedRange<Double>? { ranges[key] }

    public func wholeRange(_ key: String) -> ClosedRange<Int>? {
        ranges[key].map { Int($0.lowerBound.rounded(.up))...Int($0.upperBound.rounded(.down)) }
    }
}
