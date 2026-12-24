#if os(macOS)
import AppKit
import RightKitPresentation

extension ClipHistoryEngine {
    /// The boards in the order the person arranged them.
    public var orderedBoards: [ClipBoard] { boards.sorted { $0.order < $1.order } }
}

/// What the foot of a card can say about how big its item is. The host words and formats it.
public enum ClipSizeReading: Equatable, Sendable {
    case characters(Int)
    case bytes(Int64)
    case nothing
}

extension ClipCard {
    public var sizeReading: ClipSizeReading {
        switch item.kind {
        case .text, .code, .rich: return .characters(item.meta.chars ?? item.preview.count)
        case .link, .colour: return .nothing
        case .file, .image: return .bytes(Int64(item.size))
        }
    }
}

/// What a full preview of an item holds. How large it is drawn is the host's choice.
public struct ClipPreviewSource {
    public let kind: ClipKind
    public let title: String
    public var text = ""
    public var colour: String?
    /// An image's size in pixels, 4 by 3 when it was not kept.
    public var pixelSize: CGSize?
    public var image: NSImage?
    /// The lines of `text`.
    public var lines = 0
    public var fileCount = 0

    /// `text`, `files` and `image` are read only for the kind that shows them. Text past `textLimit`
    /// characters is cut.
    public init(item: ClipItem, textLimit: Int, text: () -> String?, files: () -> [String], image: () -> NSImage?) {
        kind = item.kind
        title = item.firstLine
        switch item.kind {
        case .image:
            pixelSize = CGSize(width: item.meta.width ?? 4, height: item.meta.height ?? 3)
            self.image = image()
        case .colour:
            self.text = item.meta.original ?? item.preview
            colour = item.meta.hex ?? item.preview
        case .file:
            self.text = files().joined(separator: "\n")
            fileCount = item.meta.count ?? 1
        case .text, .link, .code, .rich:
            self.text = BoundedText.bound(text() ?? item.preview, textLimit)
            lines = self.text.utf8.reduce(1) { $1 == 0x0A ? $0 + 1 : $0 }
        }
    }
}

extension ClipHistoryEngine {
    public func previewSource(for item: ClipItem, textLimit: Int) -> ClipPreviewSource {
        ClipPreviewSource(item: item, textLimit: textLimit, text: { self.text(for: item) },
                          files: { self.files(for: item) }, image: { self.fullImage(for: item) })
    }
}

/// What the menu of a card offers, in order. The host words each one and binds its keys.
public enum ClipCardCommand: Equatable, Sendable {
    case paste(plain: Bool)
    case copy
    case preview
    case divider
    case pin(pinned: Bool)
    /// Every board, ticked when the item is on it. The host also offers a new one here.
    case boards([Board])
    case removeFromBoard
    /// Moves an image between the screenshots and the rest.
    case screenshot(kept: Bool)
    /// Opens a link, or shows files where they are.
    case open(reveals: Bool)
    case delete

    public struct Board: Equatable, Sendable {
        public let id: String
        public let name: String
        public let ticked: Bool
    }

    /// `inBoard` is true when the strip shows one board the person made.
    public static func menu(for item: ClipItem?, inBoard: Bool, boards: [ClipBoard]) -> [ClipCardCommand] {
        var out: [ClipCardCommand] = [
            .paste(plain: false), .paste(plain: true), .copy, .preview, .divider,
            .pin(pinned: item?.pinned == true),
        ]
        out.append(.boards(boards.map {
            Board(id: $0.id, name: $0.name, ticked: item?.boards.contains($0.id) == true)
        }))
        if inBoard { out.append(.removeFromBoard) }
        if item?.kind == .image { out.append(.screenshot(kept: item?.lane == .screenshot)) }
        out.append(.divider)
        if item?.kind == .link || item?.kind == .file { out.append(.open(reveals: item?.kind == .file)) }
        out.append(.delete)
        return out
    }
}

extension ClipStripSession {
    /// Whether a press adds to the picked kinds instead of replacing them.
    public nonisolated static func isAdditivePick(_ modifiers: NSEvent.ModifierFlags) -> Bool {
        modifiers.contains(.command) || modifiers.contains(.shift)
    }
}
#endif
