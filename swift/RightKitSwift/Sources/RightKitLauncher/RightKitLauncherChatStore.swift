import Foundation

public struct RightKitLauncherChatEntry: Codable, Equatable, Identifiable, Sendable {
    public var id: String
    public var question: String
    public var answer: String
    public var provider: String?
    public var createdAt: Date
    public var pinned: Bool

    public init(id: String, question: String, answer: String, provider: String?, createdAt: Date, pinned: Bool) {
        self.id = id
        self.question = question
        self.answer = answer
        self.provider = provider
        self.createdAt = createdAt
        self.pinned = pinned
    }
}

/// Questions and answers in one JSON file the host names: every pinned one, and the newest `keep`
/// of the rest.
@MainActor
public final class RightKitLauncherChatStore {
    public nonisolated static let keep = 50

    private let fileURL: URL
    public private(set) var entries: [RightKitLauncherChatEntry] = []
    private var loaded = false
    private var preloading = false
    private var pendingSave: DispatchWorkItem?

    public init(fileURL: URL) {
        self.fileURL = fileURL
    }

    public var sorted: [RightKitLauncherChatEntry] {
        entries.sorted { $0.pinned != $1.pinned ? $0.pinned : $0.createdAt > $1.createdAt }
    }

    public func entry(_ id: String) -> RightKitLauncherChatEntry? {
        loadIfNeeded()
        return entries.first { $0.id == id }
    }

    public func add(_ entry: RightKitLauncherChatEntry) {
        loadIfNeeded()
        entries.append(entry)
        trim()
        scheduleSave()
    }

    public func setPinned(_ id: String, _ pinned: Bool) {
        loadIfNeeded()
        guard let at = entries.firstIndex(where: { $0.id == id }) else { return }
        entries[at].pinned = pinned
        trim()
        scheduleSave()
    }

    public func preload() {
        guard !loaded, !preloading else { return }
        preloading = true
        let url = fileURL
        DispatchQueue.global(qos: .utility).async { [weak self] in
            let saved = Self.readFile(url)
            DispatchQueue.main.async { [weak self] in
                MainActor.assumeIsolated {
                    guard let self else { return }
                    self.preloading = false
                    guard !self.loaded else { return }
                    self.loaded = true
                    if let saved { self.entries = saved }
                }
            }
        }
    }

    private func loadIfNeeded() {
        guard !loaded else { return }
        loaded = true
        if let saved = Self.readFile(fileURL) { entries = saved }
    }

    nonisolated private static func readFile(_ url: URL) -> [RightKitLauncherChatEntry]? {
        guard let data = try? Data(contentsOf: url),
              let saved = try? JSONDecoder().decode([RightKitLauncherChatEntry].self, from: data) else { return nil }
        return saved
    }

    private func trim() {
        let unpinned = entries.filter { !$0.pinned }.sorted { $0.createdAt > $1.createdAt }
        let dropped = Set(unpinned.dropFirst(Self.keep).map(\.id))
        if !dropped.isEmpty { entries.removeAll { dropped.contains($0.id) } }
    }

    private func scheduleSave() {
        pendingSave?.cancel()
        let work = DispatchWorkItem { [weak self] in
            MainActor.assumeIsolated { self?.save() }
        }
        pendingSave = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 1, execute: work)
    }

    private func save() {
        try? FileManager.default.createDirectory(
            at: fileURL.deletingLastPathComponent(), withIntermediateDirectories: true)
        guard let data = try? JSONEncoder().encode(entries) else { return }
        try? data.write(to: fileURL, options: .atomic)
    }
}
