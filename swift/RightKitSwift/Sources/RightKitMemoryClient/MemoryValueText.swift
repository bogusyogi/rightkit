import Foundation

/// The display text of values whose shape the memory service decides. `none` stands for a missing
/// or empty value; a list or object longer than `limit` characters is cut.
public struct MemoryValueText: Sendable {
    public let none: String
    public let limit: Int

    public init(none: String, limit: Int) {
        self.none = none
        self.limit = limit
    }

    public func text(_ value: MemoryJSON?) -> String {
        guard let value else { return none }
        switch value {
        case .null: return none
        case .string(let text): return string(text)
        case .number, .bool: return value.compact
        case .array, .object:
            let json = value.compact
            return json.count > limit ? String(json.prefix(limit)) + "…" : json
        }
    }

    public func string(_ value: String?) -> String {
        guard let value, !value.isEmpty else { return none }
        return value
    }

    public func number(_ value: Double?) -> String {
        value.map(memoryNumberString) ?? none
    }

    /// A model's state with its reason, or the value itself when it is not a state object.
    public func model(_ model: MemoryJSON?) -> String {
        guard case .object(let dict)? = model, let state = dict["state"] else { return text(model) }
        let reason = dict["reason"]
        return memoryTruthy(reason) ? "\(text(state)): \(text(reason))" : text(state)
    }

    public func uptime(_ seconds: Double?) -> String {
        guard let seconds else { return none }
        let hours = Int(seconds / 3600)
        let minutes = Int(seconds.truncatingRemainder(dividingBy: 3600) / 60)
        if hours > 0 { return "\(hours)h \(minutes)m" }
        return "\(minutes)m \(Int(seconds.truncatingRemainder(dividingBy: 60)))s"
    }

    public func counts(_ map: [String: Int]) -> String {
        let pairs = map.sorted { $0.key < $1.key }.map { "\($0.key) \($0.value)" }
        return pairs.isEmpty ? none : pairs.joined(separator: ", ")
    }
}

/// What a memory root says about its sensors.
public enum MemorySensorReading: Sendable {
    case noResident
    case notRun(compileControl: String?)
    case keys([MemorySensorKey])
}

extension MemoryRoot {
    public var sensorReading: MemorySensorReading {
        guard let sensors, sensors.resident == true else { return .noResident }
        guard let keys = sensors.keys, !keys.isEmpty else { return .notRun(compileControl: sensors.compileControl) }
        return .keys(keys)
    }
}

extension MemoryProject {
    public var isComplete: Bool {
        if case .bool(true)? = complete { return true }
        return false
    }
}

public enum MemoryProcessPhase: Sendable {
    case running
    /// Starting, stopped, latched or not installed.
    case notServing
    case other
}

extension MemoryStatus {
    public var phase: MemoryProcessPhase {
        if state == "running" { return .running }
        if state == "starting" || state == "stopped" || state == "not installed" || state.hasPrefix("latched") {
            return .notServing
        }
        return .other
    }
}

extension MemoryReviewList {
    public var approved: Int { (keep ?? 0) + (correct ?? 0) }
}

extension MemoryReviewItem {
    /// The memory's name, or its id when it has none.
    public func title(_ values: MemoryValueText) -> String {
        let text = values.text(name)
        return text == values.none ? id : text
    }
}
