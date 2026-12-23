import Foundation
import Observation

public enum DebugLogLevel: String, Codable, CaseIterable, Comparable, Sendable {
    case debug
    case info
    case warn
    case error

    private var rank: Int {
        switch self {
        case .debug: return 0
        case .info: return 1
        case .warn: return 2
        case .error: return 3
        }
    }

    public static func < (lhs: DebugLogLevel, rhs: DebugLogLevel) -> Bool { lhs.rank < rhs.rank }
}

public struct DebugLogEntry: Identifiable, Equatable, Sendable {
    public let id: UUID
    public let timestamp: Date
    public let level: DebugLogLevel
    public let category: String
    public let message: String

    public init(id: UUID = UUID(), timestamp: Date = Date(), level: DebugLogLevel, category: String, message: String) {
        self.id = id
        self.timestamp = timestamp
        self.level = level
        self.category = category
        self.message = message
    }
}

/// A capped in-memory log for an in-app viewer, mirrored to an optional JSONL store.
@Observable
@MainActor
public final class DebugLogBuffer {
    public let capacity: Int
    public private(set) var entries: [DebugLogEntry] = []

    private let store: JSONLDiagnosticStore?
    private let persistQueue: DispatchQueue

    public init(capacity: Int = 500, store: JSONLDiagnosticStore? = nil, queueLabel: String = "rightkit.debug-log.persist") {
        self.capacity = max(1, capacity)
        self.store = store
        self.persistQueue = DispatchQueue(label: queueLabel, qos: .utility)
    }

    public func log(_ message: String, level: DebugLogLevel = .info, category: String = "app") {
        let entry = DebugLogEntry(level: level, category: category, message: message)
        entries.append(entry)
        if entries.count > capacity {
            entries.removeFirst(entries.count - capacity)
        }
        persist(entry)
    }

    private func persist(_ entry: DebugLogEntry) {
        guard let store else { return }
        let event = DiagnosticEvent(name: "app.log", fields: [
            "level": entry.level.rawValue,
            "category": entry.category,
            "message": entry.message,
            "logged_at": ISO8601DateFormatter().string(from: entry.timestamp)
        ])
        persistQueue.async { _ = store.record(event) }
    }

    public func clear() {
        entries.removeAll()
    }

    public func filtered(minLevel: DebugLogLevel) -> [DebugLogEntry] {
        entries.filter { $0.level >= minLevel }
    }

    public func exportText(minLevel: DebugLogLevel = .debug) -> String {
        let formatter = ISO8601DateFormatter()
        return filtered(minLevel: minLevel)
            .map { "[\(formatter.string(from: $0.timestamp))] \($0.level.rawValue.uppercased()) \($0.category): \($0.message)" }
            .joined(separator: "\n")
    }
}
