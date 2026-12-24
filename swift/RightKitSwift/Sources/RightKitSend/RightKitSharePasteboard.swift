#if os(macOS)
import AppKit
import UniformTypeIdentifiers

public enum RightKitSharePasteboard {
    /// What the pasteboard holds that could be sent.
    public enum Content {
        case files([URL])
        case image(URL)
        case text(String)
    }

    /// Files first, then an image saved as a PNG in `folder` under the temporary directory, then text.
    public static func content(folder: String, stem: String) -> Content? {
        let board = NSPasteboard.general
        if let urls = board.readObjects(forClasses: [NSURL.self],
                                        options: [.urlReadingFileURLsOnly: true]) as? [URL], !urls.isEmpty {
            return .files(urls)
        }
        if let image = NSImage(pasteboard: board), let file = save(image, folder: folder, stem: stem) {
            return .image(file)
        }
        if let text = board.string(forType: .string), !text.isEmpty {
            return .text(text)
        }
        return nil
    }

    private static func save(_ image: NSImage, folder: String, stem: String) -> URL? {
        guard let tiff = image.tiffRepresentation,
              let bitmap = NSBitmapImageRep(data: tiff),
              let png = bitmap.representation(using: .png, properties: [:])
        else { return nil }
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(folder, isDirectory: true)
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let stamp = Int(Date().timeIntervalSince1970)
        let file = directory.appendingPathComponent("\(stem) \(stamp).png")
        do {
            try png.write(to: file)
            return file
        } catch {
            return nil
        }
    }

    public static func write(text: String) {
        let board = NSPasteboard.general
        board.clearContents()
        board.setString(text, forType: .string)
    }

    /// One image goes as both the picture and the file, anything else as files.
    public static func write(received urls: [URL]) {
        let board = NSPasteboard.general
        board.clearContents()
        if urls.count == 1, let image = NSImage(contentsOf: urls[0]) {
            board.writeObjects([image, urls[0] as NSURL])
        } else {
            board.writeObjects(urls.map { $0 as NSURL })
        }
    }

    /// The files among `paths` that are still on disk.
    public static func existing(_ paths: [String]) -> [URL] {
        paths.map { URL(fileURLWithPath: $0) }
            .filter { FileManager.default.fileExists(atPath: $0.path) }
    }

    /// Shows in Finder the files that are still on disk.
    @MainActor
    public static func reveal(_ paths: [String]) {
        let urls = existing(paths)
        if !urls.isEmpty { NSWorkspace.shared.activateFileViewerSelecting(urls) }
    }

    /// Writes the files that still exist; false when none do and the pasteboard is left alone.
    @discardableResult
    public static func write(existing paths: [String]) -> Bool {
        let urls = existing(paths)
        guard !urls.isEmpty else { return false }
        let board = NSPasteboard.general
        board.clearContents()
        board.writeObjects(urls as [NSURL])
        return true
    }

    /// Puts the last received thing back on the pasteboard.
    public static func write(_ last: RightKitShareLast) {
        if last.kind == "text", let text = last.text {
            write(text: text)
        } else if let files = last.files {
            write(existing: files)
        }
    }

    public static func isImage(_ url: URL) -> Bool {
        (try? url.resourceValues(forKeys: [.contentTypeKey]))?.contentType?.conforms(to: .image) == true
    }

    /// What dragging a file out carries.
    public static func dragItem(_ url: URL) -> NSItemProvider {
        NSItemProvider(contentsOf: url) ?? NSItemProvider(object: url as NSURL)
    }

    public static func dragItem(_ tile: RightKitShareTile) -> NSItemProvider {
        if let path = tile.path { return dragItem(URL(fileURLWithPath: path)) }
        return NSItemProvider(object: (tile.text ?? "") as NSString)
    }

    /// Puts a shelf tile back on the pasteboard.
    public static func copy(_ tile: RightKitShareTile) -> Bool {
        let board = NSPasteboard.general
        if let text = tile.text {
            board.clearContents()
            return board.setString(text, forType: .string)
        }
        guard let path = tile.path, FileManager.default.fileExists(atPath: path) else { return false }
        let url = URL(fileURLWithPath: path)
        board.clearContents()
        if let image = NSImage(contentsOf: url), isImage(url) {
            return board.writeObjects([image, url as NSURL])
        }
        return board.writeObjects([url as NSURL])
    }

    /// A BMP or TIFF rewritten as a PNG beside it, unless that name is taken.
    public static func asPNG(_ path: String) -> String {
        let url = URL(fileURLWithPath: path)
        guard ["bmp", "tif", "tiff"].contains(url.pathExtension.lowercased()),
              let image = NSImage(contentsOf: url), let tiff = image.tiffRepresentation,
              let bitmap = NSBitmapImageRep(data: tiff),
              let png = bitmap.representation(using: .png, properties: [:]) else { return path }
        let target = url.deletingPathExtension().appendingPathExtension("png")
        guard !FileManager.default.fileExists(atPath: target.path),
              (try? png.write(to: target)) != nil else { return path }
        try? FileManager.default.removeItem(at: url)
        return target.path
    }

    /// The message as a web link when that is all it is.
    public static func link(in text: String) -> URL? {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.contains(where: \.isWhitespace),
              let url = URL(string: trimmed), let scheme = url.scheme?.lowercased(),
              scheme == "http" || scheme == "https" else { return nil }
        return url
    }
}

/// Whether the pasteboard holds anything sendable, and a poll that reports changes while wanted.
@MainActor
public final class RightKitPasteboardOffer {
    private var count = -1
    private var offered = false
    private var timer: Timer?
    private var watched = 0
    private var hovering = Set<ObjectIdentifier>()
    public var onChange: (() -> Void)?

    public init() {}

    public var hasContent: Bool {
        let board = NSPasteboard.general
        let now = board.changeCount
        if now == count { return offered }
        let found = board.canReadObject(forClasses: [NSURL.self],
                                        options: [.urlReadingFileURLsOnly: true])
            || board.canReadObject(forClasses: [NSImage.self], options: nil)
            || board.availableType(from: [.string]) != nil
        count = now
        offered = found
        return found
    }

    /// Whether the pointer is over a place that would send the pasteboard.
    public var isHovered: Bool { !hovering.isEmpty }

    /// Notes one such place, and watches for changes while any is hovered.
    public func hover(_ place: ObjectIdentifier, over: Bool, every interval: TimeInterval) {
        if over { hovering.insert(place) } else { hovering.remove(place) }
        setWatching(isHovered, every: interval)
    }

    public func setWatching(_ wanted: Bool, every interval: TimeInterval) {
        if wanted, timer == nil {
            watched = NSPasteboard.general.changeCount
            timer = Timer.scheduledTimer(withTimeInterval: interval, repeats: true) { [weak self] _ in
                MainActor.assumeIsolated {
                    guard let self else { return }
                    let now = NSPasteboard.general.changeCount
                    if now != self.watched {
                        self.watched = now
                        self.onChange?()
                    }
                }
            }
        } else if !wanted {
            timer?.invalidate()
            timer = nil
        }
    }
}
#endif
