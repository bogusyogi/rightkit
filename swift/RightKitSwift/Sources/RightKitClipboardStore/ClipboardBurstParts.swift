#if os(macOS)
import AppKit
import Foundation
import RightKitLauncher

/// The pasteboard parts a history item is burst out as, one list per copy. Reads go through the payload store.
public enum ClipBurstParts {
    /// Items larger than this are not burst.
    public static let maxBytes = 32 * 1024 * 1024

    public static func parts(for item: ClipItem, disk: ClipDisk, dir: URL) -> [[RightKitBurstPart]]? {
        guard item.size <= maxBytes else { return nil }
        switch item.kind {
        case .text, .link, .colour, .code:
            guard let body = ClipPayloads.text(disk, dir, item) else { return nil }
            return [[(type: .string, data: Data(body.utf8))]]
        case .rich:
            guard let body = ClipPayloads.text(disk, dir, item) else { return nil }
            var parts: [RightKitBurstPart] = []
            if let html = ClipPayloads.data(disk, dir, item, "html") { parts.append((type: .html, data: html)) }
            if let rtf = ClipPayloads.data(disk, dir, item, "rtf") { parts.append((type: .rtf, data: rtf)) }
            parts.append((type: .string, data: Data(body.utf8)))
            return [parts]
        case .image:
            guard let png = ClipPayloads.imageData(disk, dir, item) else { return nil }
            return [[(type: .png, data: png)]]
        case .file:
            let paths = ClipPayloads.files(disk, dir, item)
            guard !paths.isEmpty else { return nil }
            return paths.map { [(type: .fileURL, data: Data(URL(fileURLWithPath: $0).absoluteString.utf8))] }
        }
    }
}
#endif
