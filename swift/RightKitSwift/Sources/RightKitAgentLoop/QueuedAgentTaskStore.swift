import Foundation

/// A task the agent wrote down for a computer that was not reachable when it was asked.
public struct QueuedAgentTask: Codable, Equatable, Sendable, Identifiable {
    public let id: String
    public let text: String
    public let acting: Bool
    public let queued: Date

    public init(id: String, text: String, acting: Bool, queued: Date) {
        self.id = id
        self.text = text
        self.acting = acting
        self.queued = queued
    }
}

/// A capped, expiring queue of ``QueuedAgentTask`` kept as one JSON file. The app supplies the file
/// location and the failure note; a nil file means nothing is kept.
public struct QueuedAgentTaskStore: Sendable {
    public let file: URL?
    public let maxAge: TimeInterval
    public let maxCount: Int
    public let onSaveFailure: (@Sendable () -> Void)?

    public init(file: URL?, maxAge: TimeInterval = 7 * 24 * 3600, maxCount: Int = 20,
                onSaveFailure: (@Sendable () -> Void)? = nil) {
        self.file = file
        self.maxAge = maxAge
        self.maxCount = maxCount
        self.onSaveFailure = onSaveFailure
    }

    public func load() -> [QueuedAgentTask] {
        guard let file, let data = try? Data(contentsOf: file),
              let all = try? JSONDecoder().decode([QueuedAgentTask].self, from: data) else { return [] }
        return all.filter { Date.now.timeIntervalSince($0.queued) < maxAge }
    }

    @discardableResult
    public func add(text: String, acting: Bool) -> Bool {
        let all = load()
        guard all.count < maxCount else { return false }
        save(all + [QueuedAgentTask(id: UUID().uuidString, text: text, acting: acting, queued: .now)])
        return true
    }

    public func remove(id: String) {
        let all = load()
        guard all.contains(where: { $0.id == id }) else { return }
        save(all.filter { $0.id != id })
    }

    private func save(_ tasks: [QueuedAgentTask]) {
        guard let file else { return }
        do {
            try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
            try JSONEncoder().encode(tasks).write(
                to: file, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
        } catch {
            onSaveFailure?()
        }
    }
}
