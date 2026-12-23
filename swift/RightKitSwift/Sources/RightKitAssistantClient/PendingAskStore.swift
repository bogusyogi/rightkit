import Foundation

/// An assistant question that was sent to a computer and has not been answered yet. It is kept so the answer can
/// be shown again after the app is closed.
public struct PendingAsk: Codable, Equatable, Sendable {
    public let task: String
    public let peerID: String
    public let started: Date
    public let acting: Bool

    public init(task: String, peerID: String, started: Date, acting: Bool = false) {
        self.task = task
        self.peerID = peerID
        self.started = started
        self.acting = acting
    }

    private enum Keys: String, CodingKey { case task, peerID, started, acting }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        task = try c.decode(String.self, forKey: .task)
        peerID = try c.decode(String.self, forKey: .peerID)
        started = try c.decode(Date.self, forKey: .started)
        acting = try c.decodeIfPresent(Bool.self, forKey: .acting) ?? false
    }
}

/// The pending questions kept as one JSON file, each dropped once it is older than `maxAge`. The app supplies the
/// file location and the failure note; a nil file means nothing is kept.
public struct PendingAskStore: Sendable {
    public let file: URL?
    public let maxAge: TimeInterval
    public let onSaveFailure: (@Sendable () -> Void)?

    public init(file: URL?, maxAge: TimeInterval = 3600, onSaveFailure: (@Sendable () -> Void)? = nil) {
        self.file = file
        self.maxAge = maxAge
        self.onSaveFailure = onSaveFailure
    }

    public func load() -> [PendingAsk] {
        guard let file, let data = try? Data(contentsOf: file),
              let all = try? JSONDecoder().decode([PendingAsk].self, from: data) else { return [] }
        return all.filter { Date.now.timeIntervalSince($0.started) < maxAge }
    }

    public func entry(task: String) -> PendingAsk? { load().first { $0.task == task } }

    /// Replaces any earlier question with the same task text.
    public func add(_ ask: PendingAsk) {
        save(load().filter { $0.task != ask.task } + [ask])
    }

    public func remove(task: String) {
        let all = load()
        guard all.contains(where: { $0.task == task }) else { return }
        save(all.filter { $0.task != task })
    }

    private func save(_ asks: [PendingAsk]) {
        guard let file else { return }
        do {
            try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
            try JSONEncoder().encode(asks).write(
                to: file, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
        } catch {
            onSaveFailure?()
        }
    }
}
