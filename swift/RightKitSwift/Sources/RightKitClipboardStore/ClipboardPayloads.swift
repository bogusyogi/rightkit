#if os(macOS)
import Foundation

/// Typed reads of one history item's sealed payload files. Which payload each kind holds is decided here.
public enum ClipPayloads {
    public static func data(_ disk: ClipDisk, _ dir: URL, _ item: ClipItem, _ ext: String) -> Data? {
        disk.seal.read(ClipDisk.payloadURL(dir, item.id, ext))
    }

    public static func text(_ disk: ClipDisk, _ dir: URL, _ item: ClipItem) -> String? {
        switch item.kind {
        case .image, .file: return nil
        default: break
        }
        guard let bytes = data(disk, dir, item, "txt") else { return nil }
        return String(data: bytes, encoding: .utf8)
    }

    public static func files(_ disk: ClipDisk, _ dir: URL, _ item: ClipItem) -> [String] {
        guard item.kind == .file, let bytes = data(disk, dir, item, "files.json"),
              let list = ClipJSON.parse(bytes)?.objectValue?["paths"]?.arrayValue else { return [] }
        return list.compactMap { $0.stringValue }
    }

    public static func imageData(_ disk: ClipDisk, _ dir: URL, _ item: ClipItem) -> Data? {
        item.kind == .image ? data(disk, dir, item, "png") : nil
    }

    public static func htmlData(_ disk: ClipDisk, _ dir: URL, _ item: ClipItem) -> Data? {
        item.kind == .rich ? data(disk, dir, item, "html") : nil
    }

    public static func rtfData(_ disk: ClipDisk, _ dir: URL, _ item: ClipItem) -> Data? {
        item.kind == .rich ? data(disk, dir, item, "rtf") : nil
    }
}
#endif
