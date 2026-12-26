#if canImport(UIKit) && !os(watchOS)
import AVFoundation
import PDFKit
import UIKit

/// One picture of a saved source file.
public enum SourceThumbnail {
    /// Images load directly, PDFs render page 1, video pulls an early frame. Audio and
    /// unreadable files return nil.
    public static func image(for url: URL) async -> UIImage? {
        if let image = UIImage(contentsOfFile: url.path) { return image }

        if url.pathExtension.lowercased() == "pdf",
           let page = PDFDocument(url: url)?.page(at: 0) {
            return page.thumbnail(of: CGSize(width: 1000, height: 1400), for: .mediaBox)
        }

        let asset = AVURLAsset(url: url)
        guard (try? await asset.loadTracks(withMediaType: .video))?.isEmpty == false else { return nil }
        let generator = AVAssetImageGenerator(asset: asset)
        generator.appliesPreferredTrackTransform = true
        // A frame at 1s beats frame 0, which is often a black fade-in.
        let time = CMTime(seconds: 1, preferredTimescale: 600)
        guard let cgImage = try? await generator.image(at: time).image else { return nil }
        return UIImage(cgImage: cgImage)
    }
}
#endif
