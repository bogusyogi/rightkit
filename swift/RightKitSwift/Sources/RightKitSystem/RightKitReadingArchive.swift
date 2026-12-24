import Foundation

/// The last good readings and the back-off deadlines of a polling app, in `UserDefaults`. An entry
/// that no longer decodes is dropped alone.
public struct RightKitReadingArchive<Entry: Codable>: Sendable {
    private struct Lossy: Decodable {
        let entry: Entry?
        init(from decoder: Decoder) throws {
            entry = try? Entry(from: decoder)
        }
    }

    nonisolated(unsafe) private let defaults: UserDefaults
    private let key: String
    private let backoffKey: String
    private let primarySource: String

    /// `primarySource` keeps the bare `backoffKey`; every other source gets a suffix.
    public init(defaults: UserDefaults, key: String, backoffKey: String, primarySource: String) {
        self.defaults = defaults
        self.key = key
        self.backoffKey = backoffKey
        self.primarySource = primarySource
    }

    public func load() -> [Entry] {
        guard let data = defaults.data(forKey: key),
              let lossy = try? JSONDecoder().decode([Lossy].self, from: data)
        else { return [] }
        return lossy.compactMap(\.entry)
    }

    public func save(_ entries: [Entry]) {
        guard let data = try? JSONEncoder().encode(entries) else { return }
        defaults.set(data, forKey: key)
    }

    public func backoffUntil(_ source: String, now: Date = Date()) -> Date? {
        guard let date = defaults.object(forKey: backoffKey(for: source)) as? Date,
              date > now else {
            return nil
        }
        return date
    }

    public func setBackoffUntil(_ date: Date?, source: String) {
        let key = backoffKey(for: source)
        if let date {
            defaults.set(date, forKey: key)
        } else {
            defaults.removeObject(forKey: key)
        }
    }

    private func backoffKey(for source: String) -> String {
        source == primarySource ? backoffKey : "\(backoffKey).\(source)"
    }
}
