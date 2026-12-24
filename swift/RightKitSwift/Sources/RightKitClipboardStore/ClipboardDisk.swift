#if os(macOS)
import Foundation
import ImageIO

public struct ClipLoaded: Sendable {
    public var items: [ClipItem] = []
    public var boards: [ClipBoard] = []
    public var state: ClipLoadState = .ok
    public var lockFD: Int32 = -1
    public var thumbSizes: [String: Int] = [:]
    public var appColours: [String: String] = [:]
}

public final class ClipUndo: @unchecked Sendable {
    public let items: [ClipItem]
    public let boardPositions: [String: [String: Int]]
    private let lock = NSLock()
    private var payloads: [String: [String: Data]] = [:]
    private var moved: [String: URL] = [:]
    private var finished = false

    public init(items: [ClipItem], boardPositions: [String: [String: Int]]) {
        self.items = items
        self.boardPositions = boardPositions
    }

    public var count: Int { items.count }

    public var isActive: Bool {
        lock.lock(); defer { lock.unlock() }
        return !finished
    }

    public func finish() -> Bool {
        lock.lock(); defer { lock.unlock() }
        if finished { return false }
        finished = true
        return true
    }

    func store(id: String, ext: String, data: Data) {
        lock.lock(); defer { lock.unlock() }
        payloads[id, default: [:]][ext] = data
    }

    func store(id: String, movedTo url: URL) {
        lock.lock(); defer { lock.unlock() }
        moved[id] = url
    }

    func take(id: String) -> (payload: [String: Data], moved: URL?) {
        lock.lock(); defer { lock.unlock() }
        return (payloads[id] ?? [:], moved[id])
    }

    func movedFiles() -> [URL] {
        lock.lock(); defer { lock.unlock() }
        return Array(moved.values)
    }

    public func drop() {
        lock.lock(); defer { lock.unlock() }
        payloads = [:]
        moved = [:]
    }
}

public struct ClipDisk: Sendable {
    public let seal: ClipSeal
    public let defaultBoardColour: String

    public init(seal: ClipSeal, defaultBoardColour: String) {
        self.seal = seal
        self.defaultBoardColour = defaultBoardColour
    }

    static let payloadExtensions = ["txt", "png", "html", "rtf", "files.json"]
    static let undoDiskThreshold = 5 * 1024 * 1024

    public static func itemsDir(_ dir: URL) -> URL { dir.appendingPathComponent("items", isDirectory: true) }
    public static func thumbsDir(_ dir: URL) -> URL { dir.appendingPathComponent("thumbs", isDirectory: true) }
    public static func undoDir(_ dir: URL) -> URL { dir.appendingPathComponent(".undo", isDirectory: true) }
    public static func indexURL(_ dir: URL) -> URL { dir.appendingPathComponent("index.json") }
    public static func boardsURL(_ dir: URL) -> URL { dir.appendingPathComponent("boards.json") }
    public static func coloursURL(_ dir: URL) -> URL { dir.appendingPathComponent("appcolours.json") }

    public static func payloadURL(_ dir: URL, _ id: String, _ ext: String) -> URL {
        itemsDir(dir).appendingPathComponent(id + "." + ext)
    }

    public static func thumbURL(_ dir: URL, _ id: String) -> URL {
        thumbsDir(dir).appendingPathComponent(id + ".png")
    }

    public static func requiredExtension(_ kind: ClipKind) -> String {
        switch kind {
        case .text, .link, .colour, .code, .rich: return "txt"
        case .image: return "png"
        case .file: return "files.json"
        }
    }

    public static func makeDirectory(_ url: URL) {
        try? FileManager.default.createDirectory(
            at: url, withIntermediateDirectories: true,
            attributes: [.posixPermissions: 0o700])
    }

    public static func ensureLayout(_ dir: URL) {
        makeDirectory(dir)
        makeDirectory(itemsDir(dir))
        makeDirectory(thumbsDir(dir))
    }

    public func write(_ data: Data, to url: URL) throws {
        try seal.write(data, to: url)
    }

    @discardableResult
    public func writeIndex(_ items: [ClipItem], writer: String, dir: URL) -> Bool {
        (try? write(ClipIndexFile.encode(items, writer: writer), to: Self.indexURL(dir))) != nil
    }

    public func writeBoards(_ boards: [ClipBoard], dir: URL) {
        try? write(ClipBoardsFile.encode(boards), to: Self.boardsURL(dir))
    }

    public func writeColours(_ colours: [String: String], dir: URL) {
        var map: [String: ClipJSON] = [:]
        for (key, value) in colours { map[key] = .string(value) }
        try? write(Data(ClipJSONWriter.write(.object(map)).utf8), to: Self.coloursURL(dir))
    }

    public func writePayload(_ prepared: ClipPrepared, id: String, dir: URL) -> Int? {
        Self.ensureLayout(dir)
        var written: [URL] = []
        for part in prepared.payload {
            let url = Self.payloadURL(dir, id, part.ext)
            do {
                try write(part.data, to: url)
                written.append(url)
            } catch {
                for file in written { try? FileManager.default.removeItem(at: file) }
                return nil
            }
        }
        guard prepared.kind == .image,
              let png = prepared.payload.first(where: { $0.ext == "png" })?.data else { return 0 }
        return writeThumbnail(png: png, id: id, dir: dir) ?? 0
    }

    public func writeThumbnail(png: Data, id: String, dir: URL) -> Int? {
        guard let thumb = ClipImage.thumbnailPNG(from: png) else { return nil }
        Self.makeDirectory(Self.thumbsDir(dir))
        do {
            try write(thumb, to: Self.thumbURL(dir, id))
            return thumb.count
        } catch {
            return nil
        }
    }

    public static func removePayload(id: String, dir: URL) {
        let manager = FileManager.default
        for ext in payloadExtensions { try? manager.removeItem(at: payloadURL(dir, id, ext)) }
        try? manager.removeItem(at: thumbURL(dir, id))
    }

    public static func removeEverything(dir: URL) {
        let manager = FileManager.default
        for folder in [itemsDir(dir), thumbsDir(dir), undoDir(dir)] {
            for entry in (try? manager.contentsOfDirectory(atPath: folder.path)) ?? [] {
                try? manager.removeItem(at: folder.appendingPathComponent(entry))
            }
        }
    }

    /// Keeps each file's bytes as stored, so undo needs no key. A file that cannot be read is not removed.
    public func stash(ids: [String], dir: URL, undo: ClipUndo) {
        let manager = FileManager.default
        for id in ids {
            for ext in Self.payloadExtensions {
                let url = Self.payloadURL(dir, id, ext)
                guard manager.fileExists(atPath: url.path) else { continue }
                let size = (try? manager.attributesOfItem(atPath: url.path)[.size] as? Int) ?? 0
                if ext == "png", size > Self.undoDiskThreshold {
                    Self.makeDirectory(Self.undoDir(dir))
                    let target = Self.undoDir(dir).appendingPathComponent(id + ".png")
                    try? manager.removeItem(at: target)
                    if (try? manager.moveItem(at: url, to: target)) != nil {
                        chmod(target.path, 0o600)
                        undo.store(id: id, movedTo: target)
                        continue
                    }
                }
                guard let data = try? Data(contentsOf: url) else { continue }
                undo.store(id: id, ext: ext, data: data)
                try? manager.removeItem(at: url)
            }
            try? manager.removeItem(at: Self.thumbURL(dir, id))
        }
    }

    public func restore(_ undo: ClipUndo, dir: URL) {
        Self.ensureLayout(dir)
        for item in undo.items {
            let kept = undo.take(id: item.id)
            for (ext, data) in kept.payload { try? seal.atomicWrite(data, to: Self.payloadURL(dir, item.id, ext)) }
            if let file = kept.moved {
                let target = Self.payloadURL(dir, item.id, "png")
                try? FileManager.default.removeItem(at: target)
                if (try? FileManager.default.moveItem(at: file, to: target)) != nil { chmod(target.path, 0o600) }
            }
        }
    }

    public static func discard(_ undo: ClipUndo) {
        for file in undo.movedFiles() { try? FileManager.default.removeItem(at: file) }
        undo.drop()
    }

    public func load(dir: URL, writer: String) -> ClipLoaded {
        var loaded = ClipLoaded()
        Self.ensureLayout(dir)
        let manager = FileManager.default

        var lockedElsewhere = false
        let fd = open(dir.appendingPathComponent(".lock").path, O_CREAT | O_RDWR, 0o600)
        if fd >= 0 {
            if flock(fd, LOCK_EX | LOCK_NB) == 0 {
                loaded.lockFD = fd
            } else {
                close(fd)
                lockedElsewhere = true
            }
        } else {
            lockedElsewhere = true
        }

        let prepared = seal.prepare(dir: dir, owner: !lockedElsewhere)
        if prepared == .unavailable && !lockedElsewhere {
            loaded.state = .unreadable
            return loaded
        }

        var items: [ClipItem] = []
        var rewriteIndex = false
        var state: ClipLoadState = .ok
        if let data = seal.read(Self.indexURL(dir)) {
            switch ClipIndexFile.decode(data) {
            case .ok(let rows):
                items = rows
            case .newer:
                state = .newer
            case .unreadable:
                state = .unreadable
            }
        } else if manager.fileExists(atPath: Self.indexURL(dir).path) {
            state = .unreadable
        }

        var boards: [ClipBoard] = []
        if state == .ok || state == .lockedElsewhere, let data = seal.read(Self.boardsURL(dir)) {
            switch ClipBoardsFile.decode(data, defaultColour: defaultBoardColour) {
            case .ok(let rows): boards = rows
            case .newer: state = .newer
            case .unreadable: state = .unreadable
            }
        } else if state == .ok || state == .lockedElsewhere, manager.fileExists(atPath: Self.boardsURL(dir).path) {
            state = .unreadable
        }
        if state == .ok, lockedElsewhere { state = .lockedElsewhere }
        if state != .ok, state != .lockedElsewhere {
            loaded.state = state
            return loaded
        }

        let before = items.count
        items = items.filter {
            manager.fileExists(atPath: Self.payloadURL(dir, $0.id, Self.requiredExtension($0.kind)).path)
        }
        if items.count != before { rewriteIndex = true }
        items.sort { $0.lastUsedAt > $1.lastUsedAt }

        let repaired = Self.repair(boards: boards, items: items)
        if repaired.changed { rewriteIndex = rewriteIndex || repaired.itemsChanged }
        boards = repaired.boards
        items = repaired.items

        for item in items where item.kind == .image {
            let size = (try? manager.attributesOfItem(atPath: Self.thumbURL(dir, item.id).path)[.size] as? Int) ?? 0
            if size > 0 { loaded.thumbSizes[item.id] = size }
        }
        if let data = seal.read(Self.coloursURL(dir)), let map = ClipJSON.parse(data)?.objectValue {
            for (key, value) in map {
                if let hex = value.stringValue { loaded.appColours[key] = hex }
            }
        }

        if state == .ok {
            if rewriteIndex { writeIndex(items, writer: writer, dir: dir) }
            if repaired.changed { writeBoards(boards, dir: dir) }
            Self.deleteOrphans(items: items, dir: dir)
            for entry in (try? manager.contentsOfDirectory(atPath: Self.undoDir(dir).path)) ?? [] {
                try? manager.removeItem(at: Self.undoDir(dir).appendingPathComponent(entry))
            }
        }
        loaded.items = items
        loaded.boards = boards
        loaded.state = state
        return loaded
    }

    private static func deleteOrphans(items: [ClipItem], dir: URL) {
        let manager = FileManager.default
        let ids = Set(items.map { $0.id })
        for entry in (try? manager.contentsOfDirectory(atPath: itemsDir(dir).path)) ?? [] {
            guard !entry.hasPrefix("."), let dot = entry.firstIndex(of: ".") else { continue }
            if !ids.contains(String(entry[..<dot])) {
                try? manager.removeItem(at: itemsDir(dir).appendingPathComponent(entry))
            }
        }
        let images = Set(items.filter { $0.kind == .image }.map { $0.id })
        for entry in (try? manager.contentsOfDirectory(atPath: thumbsDir(dir).path)) ?? [] {
            guard !entry.hasPrefix("."), entry.hasSuffix(".png") else { continue }
            if !images.contains(String(entry.dropLast(4))) {
                try? manager.removeItem(at: thumbsDir(dir).appendingPathComponent(entry))
            }
        }
    }

    public static func repair(boards: [ClipBoard], items: [ClipItem])
        -> (boards: [ClipBoard], items: [ClipItem], changed: Bool, itemsChanged: Bool) {
        var changed = false
        var itemsChanged = false
        var sorted = boards.sorted { $0.order < $1.order }
        for index in sorted.indices where sorted[index].order != index {
            sorted[index].order = index
            changed = true
        }
        let boardIDs = Set(sorted.map { $0.id })
        var fixed = items
        for index in fixed.indices {
            let kept = fixed[index].boards.filter { boardIDs.contains($0) }
            if kept != fixed[index].boards {
                fixed[index].boards = kept
                itemsChanged = true
                changed = true
            }
        }
        let byID = Dictionary(fixed.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        for index in sorted.indices {
            let boardID = sorted[index].id
            var order: [String] = []
            var seen = Set<String>()
            for id in sorted[index].itemOrder {
                if let item = byID[id], item.boards.contains(boardID), seen.insert(id).inserted { order.append(id) }
            }
            let missing = fixed.filter { $0.boards.contains(boardID) && !seen.contains($0.id) }
                .sorted { $0.lastUsedAt > $1.lastUsedAt }
            order += missing.map { $0.id }
            if order != sorted[index].itemOrder {
                sorted[index].itemOrder = order
                changed = true
            }
        }
        return (sorted, fixed, changed, itemsChanged)
    }
}

public enum ClipImage {
    public static func dimensions(of data: Data) -> (width: Int, height: Int)? {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil),
              CGImageSourceGetCount(source) > 0,
              let props = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let width = props[kCGImagePropertyPixelWidth] as? Int,
              let height = props[kCGImagePropertyPixelHeight] as? Int else { return nil }
        return (width, height)
    }

    public static func png(fromImageData data: Data) -> Data? {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil),
              let image = CGImageSourceCreateImageAtIndex(source, 0, nil) else { return nil }
        return encode(image)
    }

    public static func thumbnailPNG(from data: Data, maxSide: Int = 320) -> Data? {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil) else { return nil }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceShouldCacheImmediately: true,
            kCGImageSourceThumbnailMaxPixelSize: maxSide,
        ]
        guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else { return nil }
        return encode(image)
    }

    private static func encode(_ image: CGImage) -> Data? {
        let out = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(out, "public.png" as CFString, 1, nil) else { return nil }
        CGImageDestinationAddImage(destination, image, nil)
        guard CGImageDestinationFinalize(destination) else { return nil }
        return out as Data
    }
}
#endif
