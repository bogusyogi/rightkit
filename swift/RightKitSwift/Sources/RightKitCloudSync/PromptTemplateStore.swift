import Foundation
import Observation

public struct PromptTemplate: Identifiable, Codable, Hashable, Sendable {
    public let id: UUID
    public var command: String
    public var title: String
    public var body: String
    public var updatedAt: Date

    public init(id: UUID = UUID(), command: String, title: String, body: String, updatedAt: Date = Date()) {
        self.id = id
        self.command = Self.normalizeCommand(command)
        self.title = title
        self.body = body
        self.updatedAt = updatedAt
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        id = try container.decode(UUID.self, forKey: .id)
        command = try container.decode(String.self, forKey: .command)
        title = try container.decode(String.self, forKey: .title)
        body = try container.decode(String.self, forKey: .body)
        updatedAt = try container.decodeIfPresent(Date.self, forKey: .updatedAt)
            ?? Date(timeIntervalSince1970: 0)
    }

    public static func normalizeCommand(_ raw: String) -> String {
        raw.lowercased()
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .filter { !$0.isWhitespace }
    }

    /// A template needs a command, a title and a body.
    public static func isComplete(command: String, title: String, body: String) -> Bool {
        [command, title, body].allSatisfy { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
    }
}

/// Slash-command prompt templates persisted in `UserDefaults`, with tombstones for sync.
@MainActor
@Observable
public final class PromptTemplateStore {
    public enum SaveResult: Equatable, Sendable {
        case saved, incomplete, commandTaken
        /// The stored templates could not be read, or the edited one is gone.
        case refused
    }

    public private(set) var templates: [PromptTemplate]

    public private(set) var tombstones: [UUID: Date]

    /// False when the stored templates or tombstones could not be decoded. Nothing is then
    /// changed, saved or synced.
    public let isLoaded: Bool

    @ObservationIgnored public var onLocalChange: (@MainActor () -> Void)?

    private let defaultsKey: String
    private let tombstonesKey: String
    private let userDefaults: UserDefaults
    private let now: @Sendable () -> Date

    public init(
        defaultsKey: String,
        tombstonesKey: String,
        seedTemplates: [PromptTemplate] = [],
        userDefaults: UserDefaults = .standard,
        now: @escaping @Sendable () -> Date = { Date() }
    ) {
        self.defaultsKey = defaultsKey
        self.tombstonesKey = tombstonesKey
        self.userDefaults = userDefaults
        self.now = now
        var loaded = true
        var templates = seedTemplates
        var tombstones: [UUID: Date] = [:]
        if let stored = userDefaults.object(forKey: defaultsKey) {
            if let data = stored as? Data,
               let decoded = try? JSONDecoder().decode([PromptTemplate].self, from: data) {
                templates = decoded
            } else {
                loaded = false
            }
        }
        if let stored = userDefaults.object(forKey: tombstonesKey) {
            if let data = stored as? Data,
               let decoded = try? JSONDecoder().decode([String: Date].self, from: data) {
                tombstones = Dictionary(uniqueKeysWithValues: decoded.compactMap { key, date in
                    UUID(uuidString: key).map { ($0, date) }
                })
            } else {
                loaded = false
            }
        }
        self.isLoaded = loaded
        self.templates = loaded ? templates : []
        self.tombstones = loaded ? tombstones : [:]
    }

    /// The normalized command a link names, and the body of the template saved under it, if any.
    public func template(forCommand raw: String) -> (command: String, body: String?) {
        let command = PromptTemplate.normalizeCommand(raw)
        return (command, templates.first(where: { $0.command == command })?.body)
    }

    public func matching(_ query: String) -> [PromptTemplate] {
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !trimmed.isEmpty else { return templates }
        return templates.filter {
            $0.command.contains(trimmed) || $0.title.lowercased().contains(trimmed)
        }
    }

    public func resolveSlashCommand(_ text: String) -> PromptTemplate? {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.hasPrefix("/") else { return nil }
        let command = PromptTemplate.normalizeCommand(String(trimmed.dropFirst()))
        guard !command.isEmpty else { return nil }
        return templates.first { $0.command == command }
    }

    @discardableResult
    public func add(command: String, title: String, body: String) -> PromptTemplate? {
        let normalized = PromptTemplate.normalizeCommand(command)
        guard isLoaded, PromptTemplate.isComplete(command: normalized, title: title, body: body),
              !templates.contains(where: { $0.command == normalized })
        else {
            return nil
        }
        let template = PromptTemplate(command: normalized, title: title, body: body, updatedAt: now())
        templates.insert(template, at: 0)
        persist()
        onLocalChange?()
        return template
    }

    /// Stores an edit of `editing`, or else a new template. Anything but `saved` wrote nothing.
    public func save(command: String, title: String, body: String, editing: PromptTemplate?) -> SaveResult {
        guard PromptTemplate.isComplete(command: command, title: title, body: body) else { return .incomplete }
        let normalized = PromptTemplate.normalizeCommand(command)
        guard !templates.contains(where: { $0.command == normalized && $0.id != editing?.id }) else { return .commandTaken }
        guard var existing = editing else {
            return add(command: normalized, title: title, body: body) == nil ? .refused : .saved
        }
        guard isLoaded, templates.contains(where: { $0.id == existing.id }) else { return .refused }
        existing.command = normalized
        existing.title = title
        existing.body = body
        update(existing)
        return .saved
    }

    /// Removes the templates at `offsets` of the list `matching(query)` shows.
    public func remove(at offsets: IndexSet, matching query: String) {
        let shown = matching(query)
        for id in offsets.map({ shown[$0].id }) { remove(id) }
    }

    public func remove(_ id: PromptTemplate.ID) {
        guard isLoaded else { return }
        templates.removeAll { $0.id == id }
        tombstones[id] = now()
        persist()
        onLocalChange?()
    }

    public func update(_ template: PromptTemplate) {
        guard isLoaded, let index = templates.firstIndex(where: { $0.id == template.id }) else { return }
        var stamped = template
        stamped.updatedAt = max(now(), templates[index].updatedAt.addingTimeInterval(0.001))
        templates[index] = stamped
        persist()
        onLocalChange?()
    }

    func applyRemote(upserts: [PromptTemplate], deletedIDs: Set<UUID>) {
        guard isLoaded else { return }
        for id in deletedIDs {
            templates.removeAll { $0.id == id }
            tombstones[id] = tombstones[id] ?? now()
        }
        for remote in upserts where tombstones[remote.id] == nil {
            if let index = templates.firstIndex(where: { $0.id == remote.id }) {
                guard templates[index].updatedAt < remote.updatedAt else { continue }
                templates[index] = remote
            } else {
                templates.append(remote)
            }
        }
        persist()
    }

    private func persist() {
        if let data = try? JSONEncoder().encode(templates) {
            userDefaults.set(data, forKey: defaultsKey)
        }
        if let data = try? JSONEncoder().encode(
            Dictionary(uniqueKeysWithValues: tombstones.map { ($0.key.uuidString, $0.value) })
        ) {
            userDefaults.set(data, forKey: tombstonesKey)
        }
    }
}
