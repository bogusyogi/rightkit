import Foundation

/// One action left for the app to run at its next foreground. A newer action replaces it, and an
/// old one is dropped. Callers that can race across processes wrap ``take(now:)`` in their lock.
public struct PendingActionSlot {
    private let defaults: UserDefaults?
    private let actionKey: String
    private let savedAtKey: String
    private let maxAge: TimeInterval

    public init(defaults: UserDefaults?, actionKey: String, savedAtKey: String, maxAge: TimeInterval) {
        self.defaults = defaults
        self.actionKey = actionKey
        self.savedAtKey = savedAtKey
        self.maxAge = maxAge
    }

    public func save(_ value: String, now: Date = Date()) {
        defaults?.set(value, forKey: actionKey)
        defaults?.set(now, forKey: savedAtKey)
        defaults?.synchronize()
    }

    /// Removes the stored action and returns it if it is still fresh.
    public func take(now: Date = Date()) -> String? {
        defaults?.synchronize()
        guard let value = defaults?.string(forKey: actionKey) else { return nil }
        defaults?.removeObject(forKey: actionKey)
        let savedAt = defaults?.object(forKey: savedAtKey) as? Date
        defaults?.removeObject(forKey: savedAtKey)
        defaults?.synchronize()
        guard let savedAt, now.timeIntervalSince(savedAt) <= maxAge else { return nil }
        return value
    }
}

public enum BackupExclusion {
    /// Keeps a whole App Group container out of device backups.
    @discardableResult
    public static func excludeAppGroup(_ groupID: String) -> Bool {
        excludeIfPossible(FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: groupID))
    }

    @discardableResult
    public static func excludeIfPossible(_ url: URL?) -> Bool {
        guard var url else { return false }
        do {
            var values = URLResourceValues()
            values.isExcludedFromBackup = true
            try url.setResourceValues(values)
            return true
        } catch {
            return false
        }
    }
}
