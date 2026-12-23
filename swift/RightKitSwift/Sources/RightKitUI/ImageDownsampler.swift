#if canImport(UIKit) && !os(watchOS)
import Foundation
import ImageIO
import os
import UIKit
import UniformTypeIdentifiers

/// Shrinks oversized image attachments to a PNG; returns the original bytes when it cannot.
public enum ImageDownsampler {
    public static let maxLongestSide: Int = 2000
    private static let log = Logger(subsystem: Bundle.main.bundleIdentifier ?? "rightkit", category: "attachments")

    public struct Fitted {
        public let data: Data
        public let contentType: String
        public let filename: String
    }

    /// A thumbnail of the picture at a file, made off the caller's actor; the whole picture when it cannot be shrunk.
    public static func thumbnail(file: URL, size: CGSize) async -> UIImage? {
        await Task.detached(priority: .utility) { () -> UIImage? in
            guard let full = UIImage(contentsOfFile: file.path) else { return nil }
            return full.preparingThumbnail(of: size) ?? full
        }.value
    }

    public static func ensureFits(
        data: Data,
        contentType: String,
        filename: String,
    ) -> Fitted {
        guard contentType.hasPrefix("image/") else {
            return Fitted(data: data, contentType: contentType, filename: filename)
        }
        guard let source = CGImageSourceCreateWithData(data as CFData, nil),
              let props = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let width = props[kCGImagePropertyPixelWidth] as? Int,
              let height = props[kCGImagePropertyPixelHeight] as? Int else {
            Self.log.error("Image attachment could not be read for downsampling; uploading the original bytes.")
            return Fitted(data: data, contentType: contentType, filename: filename)
        }
        if max(width, height) <= maxLongestSide {
            return Fitted(data: data, contentType: contentType, filename: filename)
        }

        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceShouldCacheImmediately: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: maxLongestSide
        ]
        guard let cg = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else {
            Self.log.error("Oversized image attachment could not be downsampled; uploading the original bytes.")
            return Fitted(data: data, contentType: contentType, filename: filename)
        }

        let pngData = NSMutableData()
        guard let dest = CGImageDestinationCreateWithData(pngData, UTType.png.identifier as CFString, 1, nil) else {
            Self.log.error("Downsampled image attachment could not be re-encoded as PNG; uploading the original bytes.")
            return Fitted(data: data, contentType: contentType, filename: filename)
        }
        CGImageDestinationAddImage(dest, cg, nil)
        guard CGImageDestinationFinalize(dest) else {
            Self.log.error("Downsampled image attachment could not be re-encoded as PNG; uploading the original bytes.")
            return Fitted(data: data, contentType: contentType, filename: filename)
        }

        let newName: String = {
            let base = (filename as NSString).deletingPathExtension
            return base.isEmpty ? filename : "\(base).png"
        }()

        return Fitted(data: pngData as Data, contentType: "image/png", filename: newName)
    }
}
#endif
