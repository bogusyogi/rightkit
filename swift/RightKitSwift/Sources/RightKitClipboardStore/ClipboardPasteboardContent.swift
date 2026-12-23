#if os(macOS)
import Foundation
import RightKitLauncher

/// What a history item puts on the pasteboard: its full flavours, or the plain text a plain paste carries.
public enum ClipPasteboardContent {
    public static func content(for item: ClipItem, plain: Bool, disk: ClipDisk, dir: URL) -> RightKitPasteboardContent? {
        if plain, item.kind != .image { return plainText(for: item, disk: disk, dir: dir).map { .text($0) } }
        switch item.kind {
        case .text, .link, .colour, .code:
            return ClipPayloads.text(disk, dir, item).map { .text($0) }
        case .rich:
            guard let body = ClipPayloads.text(disk, dir, item) else { return nil }
            return .rich(text: body, html: ClipPayloads.data(disk, dir, item, "html"),
                         rtf: ClipPayloads.data(disk, dir, item, "rtf"))
        case .image:
            return ClipPayloads.imageData(disk, dir, item).map { .png($0) }
        case .file:
            let paths = ClipPayloads.files(disk, dir, item)
            return paths.isEmpty ? nil : .files(paths)
        }
    }

    /// The plain text of an item; nil when it has none (an image, or a file entry with no paths).
    public static func plainText(for item: ClipItem, disk: ClipDisk, dir: URL) -> String? {
        switch item.kind {
        case .text, .code, .rich:
            return ClipPayloads.text(disk, dir, item)
        case .colour:
            return item.meta.original ?? ClipPayloads.text(disk, dir, item)
        case .link:
            return item.preview.isEmpty
                ? ClipPayloads.text(disk, dir, item)?.trimmingCharacters(in: .whitespacesAndNewlines)
                : item.preview
        case .file:
            let paths = ClipPayloads.files(disk, dir, item)
            return paths.isEmpty ? nil : paths.joined(separator: "\n")
        case .image:
            return nil
        }
    }
}
#endif
