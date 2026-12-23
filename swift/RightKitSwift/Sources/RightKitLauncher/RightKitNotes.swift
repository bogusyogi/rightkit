#if os(macOS)
import AppKit
import Foundation

public struct RightKitNote: Equatable, Identifiable {
    public var id: String
    public var text: String
    public var createdAt: Date
    public var updatedAt: Date
    public var deletedAt: Date?
    public var pinned: Bool = false

    public var title: String { RightKitNoteFile.title(of: text) }
}

public enum RightKitNoteFile {
    public static func headed(_ text: String) -> String {
        var lines = text.components(separatedBy: "\n")
        guard let index = lines.firstIndex(where: { !$0.trimmingCharacters(in: .whitespaces).isEmpty }) else {
            return text
        }
        let line = lines[index].trimmingCharacters(in: .whitespaces)
        if !line.hasPrefix("#") {
            lines[index] = "# " + line
        }
        return lines.joined(separator: "\n")
    }

    public static func title(of text: String, empty: String = "Empty note") -> String {
        let line = text.split(whereSeparator: { $0.isNewline })
            .map { stripHeading($0.trimmingCharacters(in: .whitespaces)) }
            .first(where: { !$0.isEmpty })
        return line.map { String($0.prefix(90)) } ?? empty
    }

    public static func stripHeading(_ line: String) -> String {
        let marks = line.prefix(while: { $0 == "#" })
        guard !marks.isEmpty, marks.count <= 6 else { return line }
        let rest = line.dropFirst(marks.count)
        guard rest.isEmpty || rest.first == " " else { return line }
        return rest.trimmingCharacters(in: .whitespaces)
    }

    public static func fileName(title: String, id: String) -> String {
        var slug = ""
        for character in title.lowercased() {
            if character.isLetter || character.isNumber {
                slug.append(character)
            } else if !slug.isEmpty, slug.last != "-" {
                slug.append("-")
            }
        }
        while slug.last == "-" { slug.removeLast() }
        if slug.isEmpty { slug = "note" }
        let suffix = id.replacingOccurrences(of: "-", with: "").prefix(8).lowercased()
        return String(slug.prefix(40)) + "-" + suffix + ".md"
    }

    public static func isSafeName(_ name: String) -> Bool {
        name.hasSuffix(".md") && name.count > 3 && !name.hasPrefix(".")
            && !name.contains("/") && !name.contains("\\") && !name.contains(":") && !name.contains("\0")
    }
}

public enum RightKitNoteMarkdown {
    public static func inline(_ text: String) -> AttributedString {
        var options = AttributedString.MarkdownParsingOptions()
        options.interpretedSyntax = .inlineOnlyPreservingWhitespace
        return (try? AttributedString(markdown: text, options: options)) ?? AttributedString(text)
    }

    public static func document(_ text: String) -> AttributedString {
        let lines = text.components(separatedBy: "\n")
            .map { RightKitNoteFile.stripHeading($0.trimmingCharacters(in: .whitespaces)) }
        return inline(lines.joined(separator: "\n"))
    }
}

@MainActor
public final class RightKitNotes {
    public static let retention: TimeInterval = 30 * 86_400

    public private(set) var notes: [RightKitNote] = []
    private var loaded = false
    private var pendingWrites: Set<String> = []
    private var saveWork: [String: DispatchWorkItem] = [:]
    public static let saveDelay: TimeInterval = 0.8
    private let location: () -> URL

    public init(folder: @escaping () -> URL) {
        location = folder
        _ = NotificationCenter.default.addObserver(forName: NSApplication.willTerminateNotification,
                                                   object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.flushPending() }
        }
    }

    public var folder: URL { location() }

    public var trashFolder: URL {
        folder.appendingPathComponent(".trash", isDirectory: true)
    }

    private var indexURL: URL { folder.appendingPathComponent("notes-index.json") }

    private struct NoteIndex: Codable {
        struct Entry: Codable {
            var pinned: Bool?
            var deletedAt: Date?
        }
        var version = 1
        var notes: [String: Entry] = [:]
    }

    public var live: [RightKitNote] {
        loadIfNeeded()
        return notes.filter { $0.deletedAt == nil }
            .sorted { $0.pinned != $1.pinned ? $0.pinned : $0.updatedAt > $1.updatedAt }
    }

    public var trashed: [RightKitNote] {
        loadIfNeeded()
        return notes.filter { $0.deletedAt != nil }.sorted { ($0.deletedAt ?? .distantPast) > ($1.deletedAt ?? .distantPast) }
    }

    public func note(_ id: String) -> RightKitNote? {
        loadIfNeeded()
        return notes.first { $0.id == id }
    }

    private var lastStamp: Int?

    nonisolated private static func stamp(of folder: URL, index: URL) -> Int {
        var hasher = Hasher()
        let urls = (try? FileManager.default.contentsOfDirectory(
            at: folder, includingPropertiesForKeys: [.contentModificationDateKey],
            options: [.skipsHiddenFiles])) ?? []
        for url in urls.sorted(by: { $0.lastPathComponent < $1.lastPathComponent }) {
            hasher.combine(url.lastPathComponent)
            hasher.combine((try? url.resourceValues(forKeys: [.contentModificationDateKey]))?
                .contentModificationDate?.timeIntervalSince1970 ?? 0)
        }
        hasher.combine((try? index.resourceValues(forKeys: [.contentModificationDateKey]))?
            .contentModificationDate?.timeIntervalSince1970 ?? 0)
        return hasher.finalize()
    }

    public func reloadIfChanged(then changed: @escaping @MainActor @Sendable () -> Void = {}) {
        let folder = self.folder
        let index = indexURL
        DispatchQueue.global(qos: .utility).async { [weak self] in
            let stamp = Self.stamp(of: folder, index: index)
            DispatchQueue.main.async { [weak self] in
                MainActor.assumeIsolated {
                    guard let self else { return }
                    if self.loaded, self.lastStamp == stamp { return }
                    self.reload()
                    self.lastStamp = stamp
                    changed()
                }
            }
        }
    }

    public func reload() {
        flushPending()
        loaded = true
        notes = readFiles()
    }

    @discardableResult
    public func create(_ text: String) -> RightKitNote {
        loadIfNeeded()
        let now = Date()
        let uuid = UUID().uuidString
        let content = RightKitNoteFile.headed(text)
        let name = RightKitNoteFile.fileName(title: RightKitNoteFile.title(of: content), id: uuid)
        let note = RightKitNote(id: name, text: content,
                                createdAt: now, updatedAt: now, deletedAt: nil)
        if write(content, to: fileURL(name, trashed: false)) {
            notes.append(note)
        }
        return note
    }

    public func update(_ id: String, text: String) {
        loadIfNeeded()
        guard let i = notes.firstIndex(where: { $0.id == id }), notes[i].text != text else { return }
        notes[i].text = text
        notes[i].updatedAt = Date()
        pendingWrites.insert(id)
        scheduleWrite(id)
    }

    public func delete(_ id: String) {
        loadIfNeeded()
        guard let i = notes.firstIndex(where: { $0.id == id }), notes[i].deletedAt == nil else { return }
        guard flush(id) else { return }
        let now = Date()
        guard move(id, toTrash: true) else { return }
        notes[i].deletedAt = now
        setEntry(id, pinned: notes[i].pinned, deletedAt: now)
    }

    public func restore(_ id: String) {
        loadIfNeeded()
        guard let i = notes.firstIndex(where: { $0.id == id }) else { return }
        guard flush(id) else { return }
        let now = Date()
        guard move(id, toTrash: false) else { return }
        notes[i].deletedAt = nil
        notes[i].updatedAt = now
        if let url = fileURL(id, trashed: false) {
            try? FileManager.default.setAttributes([.modificationDate: now], ofItemAtPath: url.path)
        }
        setEntry(id, pinned: notes[i].pinned, deletedAt: nil)
    }

    public func setPinned(_ id: String, _ pinned: Bool) {
        loadIfNeeded()
        guard let i = notes.firstIndex(where: { $0.id == id }), notes[i].deletedAt == nil,
              notes[i].pinned != pinned else { return }
        if setEntry(id, pinned: pinned, deletedAt: nil) {
            notes[i].pinned = pinned
        }
    }

    public func matching(_ query: String, limit: Int) -> [RightKitNote] {
        let words = query.lowercased().split(separator: " ").map(String.init)
        let all = live
        guard !words.isEmpty else { return Array(all.prefix(limit)) }
        return Array(all.filter { note in
            words.allSatisfy { note.text.range(of: $0, options: .caseInsensitive) != nil }
        }.prefix(limit))
    }

    private func scheduleWrite(_ id: String) {
        saveWork[id]?.cancel()
        let work = DispatchWorkItem { [weak self] in
            MainActor.assumeIsolated { _ = self?.flush(id) }
        }
        saveWork[id] = work
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.saveDelay, execute: work)
    }

    @discardableResult
    public func flush(_ id: String) -> Bool {
        guard pendingWrites.contains(id) else { return true }
        saveWork.removeValue(forKey: id)?.cancel()
        guard let note = notes.first(where: { $0.id == id }) else {
            pendingWrites.remove(id)
            return true
        }
        guard write(note.text, to: fileURL(id, trashed: note.deletedAt != nil)) else { return false }
        pendingWrites.remove(id)
        return true
    }

    public func flushPending() {
        for id in Array(pendingWrites) { flush(id) }
    }

    private func loadIfNeeded() {
        guard !loaded else { return }
        reload()
    }

    private func readFiles() -> [RightKitNote] {
        let index = readIndex()
        let cutoff = Date().addingTimeInterval(-Self.retention)
        var out: [RightKitNote] = []
        for trashed in [false, true] {
            for url in markdownFiles(in: trashed ? trashFolder : folder) {
                let name = url.lastPathComponent
                let values = try? url.resourceValues(forKeys: [.creationDateKey, .contentModificationDateKey])
                let modified = values?.contentModificationDate ?? Date()
                let created = values?.creationDate ?? modified
                let entry = index.notes[name]
                let deletedAt: Date? = trashed ? (entry?.deletedAt ?? modified) : nil
                if let deletedAt, deletedAt <= cutoff {
                    try? FileManager.default.removeItem(at: url)
                    continue
                }
                guard let text = try? String(contentsOf: url, encoding: .utf8) else { continue }
                out.append(RightKitNote(id: name, text: text, createdAt: created, updatedAt: modified,
                                        deletedAt: deletedAt, pinned: !trashed && entry?.pinned == true))
            }
        }
        return out
    }

    private func markdownFiles(in directory: URL) -> [URL] {
        let keys: [URLResourceKey] = [.isRegularFileKey, .isSymbolicLinkKey]
        let urls = (try? FileManager.default.contentsOfDirectory(
            at: directory, includingPropertiesForKeys: keys, options: [.skipsHiddenFiles])) ?? []
        return urls.filter { url in
            guard RightKitNoteFile.isSafeName(url.lastPathComponent) else { return false }
            let values = try? url.resourceValues(forKeys: Set(keys))
            return values?.isRegularFile == true && values?.isSymbolicLink != true
        }
    }

    private func fileURL(_ name: String, trashed: Bool) -> URL? {
        guard RightKitNoteFile.isSafeName(name) else { return nil }
        let directory = trashed ? trashFolder : folder
        let url = directory.appendingPathComponent(name)
        let values = try? url.resourceValues(forKeys: [.isSymbolicLinkKey])
        if values?.isSymbolicLink == true { return nil }
        let parent = url.resolvingSymlinksInPath().deletingLastPathComponent().path
        guard parent == directory.resolvingSymlinksInPath().path else { return nil }
        return url
    }

    private func write(_ text: String, to url: URL?) -> Bool {
        guard let url else { return false }
        ensure(url.deletingLastPathComponent())
        do {
            try Data(text.utf8).write(to: url, options: .atomic)
            return true
        } catch {
            return false
        }
    }

    private func move(_ name: String, toTrash: Bool) -> Bool {
        guard let source = fileURL(name, trashed: !toTrash),
              let target = fileURL(name, trashed: toTrash) else { return false }
        ensure(trashFolder)
        do {
            try FileManager.default.moveItem(at: source, to: target)
            return true
        } catch {
            return false
        }
    }

    private func readIndex() -> NoteIndex {
        guard let data = try? Data(contentsOf: indexURL) else { return NoteIndex() }
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        return (try? decoder.decode(NoteIndex.self, from: data)) ?? NoteIndex()
    }

    private func writeIndex(_ index: NoteIndex) -> Bool {
        ensure(folder)
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        encoder.outputFormatting = [.sortedKeys]
        guard let data = try? encoder.encode(index) else { return false }
        do {
            try data.write(to: indexURL, options: .atomic)
            return true
        } catch {
            return false
        }
    }

    private func ensure(_ directory: URL) {
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    }

    @discardableResult
    private func setEntry(_ name: String, pinned: Bool, deletedAt: Date?) -> Bool {
        var index = readIndex()
        index.notes[name] = (pinned || deletedAt != nil) ? NoteIndex.Entry(pinned: pinned, deletedAt: deletedAt) : nil
        return writeIndex(index)
    }
}

extension RightKitNotes: RightKitLauncherNoteStore {
    public func noteText(_ id: String) -> String? { note(id)?.text }
    public func saveNoteText(_ id: String, _ text: String) { update(id, text: text) }
    public func deleteStoredNote(_ id: String) { delete(id) }
    public func flushNote(_ id: String) { _ = flush(id) }
    public func flushPendingNotes() { flushPending() }
}
#endif
