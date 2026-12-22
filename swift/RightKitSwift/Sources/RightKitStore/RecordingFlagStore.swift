import Foundation

public struct RecordingFlagKeys: Sendable {
    public var active: String
    public var activeSince: String
    public var micLevel: String
    public var micLevelAt: String
    public var process: String

    public init(active: String, activeSince: String, micLevel: String, micLevelAt: String, process: String) {
        self.active = active
        self.activeSince = activeSince
        self.micLevel = micLevel
        self.micLevelAt = micLevelAt
        self.process = process
    }
}

/// The "a recording is running" flag and mic level shared with the host's extensions.
public struct RecordingFlagStore {
    private let defaults: UserDefaults?
    private let keys: RecordingFlagKeys
    private let staleAfter: TimeInterval
    private let maxActiveAge: TimeInterval

    public init(defaults: UserDefaults?, keys: RecordingFlagKeys,
                staleAfter: TimeInterval, maxActiveAge: TimeInterval) {
        self.defaults = defaults
        self.keys = keys
        self.staleAfter = staleAfter
        self.maxActiveAge = maxActiveAge
    }

    public var activityState: RecordingActivityState {
        guard defaults?.bool(forKey: keys.active) == true else { return .off }
        guard let startedAt = defaults?.object(forKey: keys.activeSince) as? Date else { return .off }
        let elapsed = Date().timeIntervalSince(startedAt)
        if elapsed <= staleAfter { return .live(startedAt: startedAt) }
        if elapsed <= maxActiveAge { return .stale(startedAt: startedAt) }
        return .off
    }

    public func resetStale() {
        guard case .stale = activityState else { return }
        clear()
    }

    public func setActive(_ active: Bool) {
        if active {
            defaults?.set(true, forKey: keys.active)
            defaults?.set(Date(), forKey: keys.activeSince)
        } else {
            clear()
        }
    }

    public func clear() {
        defaults?.removeObject(forKey: keys.active)
        defaults?.removeObject(forKey: keys.activeSince)
        defaults?.removeObject(forKey: keys.micLevel)
        defaults?.removeObject(forKey: keys.micLevelAt)
        defaults?.removeObject(forKey: keys.process)
    }

    public func saveMicLevel(_ level: Double, processHandle: String) {
        defaults?.set(level, forKey: keys.micLevel)
        defaults?.set(Date(), forKey: keys.micLevelAt)
        defaults?.set(processHandle, forKey: keys.process)
    }

    public var micLevel: Double? {
        let level = defaults?.double(forKey: keys.micLevel) ?? 0
        guard let at = defaults?.object(forKey: keys.micLevelAt) as? Date else { return nil }
        if Date().timeIntervalSince(at) > maxActiveAge { return nil }
        return min(max(level, 0), 1)
    }
}
