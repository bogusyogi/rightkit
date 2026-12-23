#if os(macOS)
import AppKit
import Foundation
import RightKitLauncher

/// The drag of one history item out of the strip. The host names the drag type, the image file and
/// draws the picture shown when the item has none.
@MainActor
public final class ClipDragSource {
    public let source: RightKitDragSource
    private let imageName: (String) -> String
    private let badge: (ClipItem) -> NSImage

    /// `imageName` receives the item's creation time as `yyyy-MM-dd 'at' HH.mm.ss`.
    public init(idType: NSPasteboard.PasteboardType, imageName: @escaping (String) -> String,
                badge: @escaping (ClipItem) -> NSImage) {
        source = RightKitDragSource(idType: idType)
        self.imageName = imageName
        self.badge = badge
    }

    public var onAccepted: ((NSPoint) -> Void)? {
        get { source.onAccepted }
        set { source.onAccepted = newValue }
    }

    public func items(for item: ClipItem, store: ClipHistoryEngine, preview: NSImage?) -> [NSDraggingItem] {
        guard let content = content(of: item, store: store) else { return [] }
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.dateFormat = "yyyy-MM-dd 'at' HH.mm.ss"
        let name = imageName(formatter.string(from: Date(timeIntervalSince1970: item.createdAt)))
        return source.items(content, id: item.id, imageName: name,
                            frame: NSRect(x: 0, y: 0, width: 160, height: 90),
                            preview: preview ?? badge(item))
    }

    private func content(of item: ClipItem, store: ClipHistoryEngine) -> RightKitPasteboardContent? {
        switch item.kind {
        case .text, .code, .colour:
            guard let text = store.text(for: item) else { return nil }
            return .text(item.kind == .colour ? (item.meta.original ?? text) : text)
        case .link:
            return store.text(for: item).map { .link($0) }
        case .rich:
            guard let text = store.text(for: item) else { return nil }
            return .rich(text: text, html: store.htmlData(for: item), rtf: nil)
        case .image:
            return store.imageData(for: item).map { .png($0) }
        case .file:
            let paths = store.files(for: item)
            return paths.isEmpty ? nil : .files(paths)
        }
    }
}
#endif
