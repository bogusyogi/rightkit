#if os(macOS)
import AppKit
import QuickLookThumbnailing
import UniformTypeIdentifiers

/// A picture of a file: a Quick Look thumbnail for images and PDFs, the Finder icon otherwise.
public enum RightKitFileThumbnail {
    @MainActor
    public static func image(for url: URL, side: CGFloat) async -> NSImage {
        let icon = NSWorkspace.shared.icon(forFile: url.path)
        guard let type = (try? url.resourceValues(forKeys: [.contentTypeKey]))?.contentType,
              type.conforms(to: .image) || type.conforms(to: .pdf) else { return icon }
        let request = QLThumbnailGenerator.Request(
            fileAt: url, size: CGSize(width: side, height: side),
            scale: NSScreen.main?.backingScaleFactor ?? 2, representationTypes: .thumbnail)
        nonisolated(unsafe) let fallback = icon
        return await withCheckedContinuation { continuation in
            QLThumbnailGenerator.shared.generateBestRepresentation(for: request) { representation, _ in
                continuation.resume(returning: representation?.nsImage ?? fallback)
            }
        }
    }
}
#endif
