#if os(macOS)
import AppKit
import Foundation
import UniformTypeIdentifiers

/// What goes on the pasteboard or into a drag. `text` also carries the kind's extra flavours.
public enum RightKitPasteboardContent: Sendable {
    case text(String)
    case link(String)
    case rich(text: String, html: Data?, rtf: Data?)
    case png(Data)
    case files([String])
}

@MainActor
public enum RightKitPasteboardWriter {
    /// Replaces `pasteboard` with `content`; `marks` are extra strings on the first item,
    /// which the host uses to recognise its own writes. False when nothing was written.
    public static func write(_ content: RightKitPasteboardContent,
                             marks: [(type: NSPasteboard.PasteboardType, value: String)],
                             to pasteboard: NSPasteboard = .general) -> Bool {
        let primary = NSPasteboardItem()
        var entries: [NSPasteboardItem] = [primary]
        switch content {
        case .text(let body), .link(let body):
            primary.setString(body, forType: .string)
        case .rich(let body, let html, let rtf):
            if let html { primary.setData(html, forType: .html) }
            if let rtf { primary.setData(rtf, forType: .rtf) }
            primary.setString(body, forType: .string)
        case .png(let png):
            primary.setData(png, forType: .png)
        case .files(let paths):
            guard let first = paths.first else { return false }
            primary.setString(URL(fileURLWithPath: first).absoluteString, forType: .fileURL)
            for path in paths.dropFirst() {
                let extra = NSPasteboardItem()
                extra.setString(URL(fileURLWithPath: path).absoluteString, forType: .fileURL)
                entries.append(extra)
            }
        }
        for mark in marks { primary.setString(mark.value, forType: mark.type) }
        pasteboard.clearContents()
        return pasteboard.writeObjects(entries)
    }
}

/// Remembers a pasteboard so it can be put back after a paste. A concealed or oversized
/// pasteboard is not read.
public enum RightKitPasteboardRestore {
    public typealias Entry = [(type: NSPasteboard.PasteboardType, data: Data)]

    private static let maxBytes = 32 * 1024 * 1024
    private static let concealedType = NSPasteboard.PasteboardType("org.nspasteboard.ConcealedType")
    public static let delaySeconds: TimeInterval = 1.5

    @MainActor
    public static func snapshot(of board: NSPasteboard = .general) -> [Entry]? {
        if board.types?.contains(concealedType) == true { return nil }
        var total = 0
        var items: [Entry] = []
        for item in board.pasteboardItems ?? [] {
            if item.types.contains(concealedType) { return nil }
            var entry: Entry = []
            for type in item.types {
                guard let data = item.data(forType: type) else { return nil }
                total += data.count
                if total > maxBytes { return nil }
                entry.append((type: type, data: data))
            }
            items.append(entry)
        }
        return items
    }

    /// Puts `saved` back unless the pasteboard changed again after `written`.
    @MainActor
    public static func restore(_ saved: [Entry], ifChangeCount written: Int, on pasteboard: NSPasteboard = .general,
                               restored: @escaping @MainActor @Sendable () -> Void) {
        let name = pasteboard.name.rawValue
        DispatchQueue.main.asyncAfter(deadline: .now() + delaySeconds) {
            MainActor.assumeIsolated {
                let board = NSPasteboard(name: NSPasteboard.Name(name))
                guard board.changeCount == written else { return }
                board.clearContents()
                var items: [NSPasteboardItem] = []
                for entry in saved {
                    let item = NSPasteboardItem()
                    for part in entry { item.setData(part.data, forType: part.type) }
                    items.append(item)
                }
                if !items.isEmpty { _ = board.writeObjects(items) }
                restored()
            }
        }
    }
}

private final class RightKitFilePromise: NSObject, NSFilePromiseProviderDelegate, @unchecked Sendable {
    private let data: Data
    private let name: String

    init(data: Data, name: String) {
        self.data = data
        self.name = name
        super.init()
    }

    func filePromiseProvider(_ filePromiseProvider: NSFilePromiseProvider, fileNameForType fileType: String) -> String {
        name
    }

    func filePromiseProvider(_ filePromiseProvider: NSFilePromiseProvider, writePromiseTo url: URL,
                             completionHandler: @escaping (Error?) -> Void) {
        do {
            try data.write(to: url, options: .atomic)
            completionHandler(nil)
        } catch {
            completionHandler(error)
        }
    }
}

private final class RightKitImageDragWriter: NSFilePromiseProvider {
    var png = Data()
    var markType = NSPasteboard.PasteboardType("public.data")
    var mark = Data()

    override func writableTypes(for pasteboard: NSPasteboard) -> [NSPasteboard.PasteboardType] {
        super.writableTypes(for: pasteboard) + [.png, markType]
    }

    override func pasteboardPropertyList(forType type: NSPasteboard.PasteboardType) -> Any? {
        switch type {
        case .png: return png
        case markType: return mark
        default: return super.pasteboardPropertyList(forType: type)
        }
    }
}

/// Builds the drag items for one stored entry. The first item carries `id` under the host's type so
/// the host's own drop targets can tell which entry is being dragged.
@MainActor
public final class RightKitDragSource: NSObject, NSDraggingSource {
    public var onAccepted: ((NSPoint) -> Void)?
    private var promise: RightKitFilePromise?
    private let idType: NSPasteboard.PasteboardType

    public init(idType: NSPasteboard.PasteboardType) {
        self.idType = idType
        super.init()
    }

    /// `imageName` names the file an image drag writes. `preview` is the picture under the pointer.
    public func items(_ content: RightKitPasteboardContent, id: String, imageName: String,
                      frame: NSRect, preview: NSImage) -> [NSDraggingItem] {
        func marked() -> NSPasteboardItem {
            let entry = NSPasteboardItem()
            entry.setData(Data(id.utf8), forType: idType)
            return entry
        }
        func dragging(_ writer: NSPasteboardWriting) -> NSDraggingItem {
            let entry = NSDraggingItem(pasteboardWriter: writer)
            entry.setDraggingFrame(frame, contents: preview)
            return entry
        }
        switch content {
        case .text(let text):
            let entry = marked()
            entry.setString(text, forType: .string)
            return [dragging(entry)]
        case .link(let text):
            let entry = marked()
            entry.setString(text, forType: .string)
            entry.setString(text, forType: .URL)
            return [dragging(entry)]
        case .rich(let text, let html, _):
            let entry = marked()
            entry.setString(text, forType: .string)
            if let html { entry.setData(html, forType: .html) }
            return [dragging(entry)]
        case .png(let png):
            let promise = RightKitFilePromise(data: png, name: imageName)
            self.promise = promise
            let writer = RightKitImageDragWriter(fileType: UTType.png.identifier, delegate: promise)
            writer.png = png
            writer.markType = idType
            writer.mark = Data(id.utf8)
            return [dragging(writer)]
        case .files(let paths):
            return paths.enumerated().map { index, path in
                let entry = index == 0 ? marked() : NSPasteboardItem()
                entry.setString(URL(fileURLWithPath: path).absoluteString, forType: .fileURL)
                return dragging(entry)
            }
        }
    }

    public func draggingSession(_ session: NSDraggingSession,
                                sourceOperationMaskFor context: NSDraggingContext) -> NSDragOperation {
        context == .outsideApplication ? [.copy, .generic] : [.copy, .generic, .move]
    }

    public func draggingSession(_ session: NSDraggingSession, endedAt screenPoint: NSPoint,
                                operation: NSDragOperation) {
        promise = nil
        if operation != [] { onAccepted?(screenPoint) }
    }
}
#endif
