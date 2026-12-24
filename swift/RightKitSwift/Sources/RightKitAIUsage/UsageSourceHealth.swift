import Foundation

/// Remembers since when each Claude usage source has not parsed, so a changed format is reported once
/// it has lasted a day.
public final class UsageSourceHealth: @unchecked Sendable {
    public enum Source: String, CaseIterable, Sendable {
        case oauth
        case desktopCache
        case cli

        var event: String {
            switch self {
            case .oauth: return "claude_usage.oauth_format_changed"
            case .desktopCache: return "claude_usage.desktop_cache_format_changed"
            case .cli: return "claude_usage.cli_format_changed"
            }
        }
    }

    private let defaults: UserDefaults
    private let key: String
    private let stoppedAfter: TimeInterval = 24 * 60 * 60
    private let log: UsageLog
    private let lock = NSLock()

    public init(defaults: UserDefaults = .standard, key: String, log: UsageLog) {
        self.defaults = defaults
        self.key = key
        self.log = log
    }

    public func noteFailure(_ source: Source, now: Date = Date()) {
        lock.lock(); defer { lock.unlock() }
        var failures = stored()
        guard failures[source.rawValue] == nil else { return }
        failures[source.rawValue] = now.timeIntervalSince1970
        defaults.set(failures, forKey: key)
        log.record(source.event, [:])
    }

    public func noteSuccess(_ source: Source) {
        lock.lock(); defer { lock.unlock() }
        var failures = stored()
        guard failures.removeValue(forKey: source.rawValue) != nil else { return }
        defaults.set(failures, forKey: key)
    }

    public func firstFailures() -> [Source: Date] {
        lock.lock(); defer { lock.unlock() }
        var result: [Source: Date] = [:]
        for (name, stamp) in stored() {
            if let source = Source(rawValue: name) { result[source] = Date(timeIntervalSince1970: stamp) }
        }
        return result
    }

    /// The sources that have not parsed for a day, and the earliest of their first failures.
    public func stopped(now: Date = Date()) -> (sources: [Source], since: Date)? {
        let stopped = firstFailures()
            .filter { now.timeIntervalSince($0.value) >= stoppedAfter }
            .sorted { $0.key.rawValue < $1.key.rawValue }
        guard let since = stopped.map(\.value).min() else { return nil }
        return (stopped.map(\.key), since)
    }

    private func stored() -> [String: Double] {
        defaults.dictionary(forKey: key) as? [String: Double] ?? [:]
    }
}
