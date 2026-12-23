#if canImport(UIKit) && !os(watchOS)
import Foundation
import ImageIO
import os
import PhotosUI
import SwiftUI
import UIKit
import UniformTypeIdentifiers

/// A file or photo picked for a message that has not been sent yet.
public struct PendingAttachment: Identifiable, Sendable, Equatable {
    public let id: UUID
    public let filename: String
    public let contentType: String
    public let data: Data

    public init(id: UUID = UUID(), filename: String, contentType: String, data: Data) {
        self.id = id
        self.filename = filename
        self.contentType = contentType
        self.data = data
    }

    public var isImage: Bool { contentType.hasPrefix("image/") }
    public var size: Int { data.count }

    public var formattedSize: String {
        let formatter = ByteCountFormatter()
        formatter.allowedUnits = [.useKB, .useMB, .useGB]
        formatter.countStyle = .file
        return formatter.string(fromByteCount: Int64(size))
    }

    /// A file name safe to write into a temporary preview folder; `fallback` covers an empty name.
    public func previewFileName(fallback: String) -> String {
        let safeName = filename.replacingOccurrences(
            of: "[^A-Za-z0-9._-]", with: "-", options: .regularExpression
        )
        return safeName.isEmpty ? fallback : safeName
    }

    /// Writes the bytes, file-protected, into an existing folder for a previewer that needs a URL.
    public func writePreviewFile(in folder: URL, fallbackName: String) throws -> URL {
        let target = folder.appendingPathComponent(previewFileName(fallback: fallbackName))
        try data.write(to: target, options: [.atomic, .completeFileProtection])
        return target
    }

    @MainActor
    public func makeThumbnail(maxSide: CGFloat = 40) -> UIImage? {
        guard isImage,
              let cg = Self.makeThumbnailCG(data: data, maxSide: maxSide) else { return nil }
        return UIImage(cgImage: cg)
    }

    @MainActor
    private static func makeThumbnailCG(data: Data, maxSide: CGFloat) -> CGImage? {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil) else { return nil }
        let pixelSize = Int(maxSide * UIScreen.main.scale)
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceShouldCacheImmediately: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: pixelSize
        ]
        return CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary)
    }
}

/// Turns picker results into ``PendingAttachment`` values, shrinking oversized images.
public enum AttachmentIngestor {
    /// `log` receives a fixed event name when a picked photo cannot be read.
    @MainActor
    public static func photoPickerAttachments(
        from items: [PhotosPickerItem],
        namePrefix: String,
        log: Logger
    ) async -> [PendingAttachment] {
        var attachments: [PendingAttachment] = []
        let stamp = Int(Date().timeIntervalSince1970)

        for (index, item) in items.enumerated() {
            do {
                guard let data = try await item.loadTransferable(type: Data.self) else { continue }
                let utType = item.supportedContentTypes.first
                let ext = utType?.preferredFilenameExtension ?? "jpg"
                let mime = utType?.preferredMIMEType ?? "image/jpeg"
                attachments.append(fitted(data: data, contentType: mime, filename: "\(namePrefix)-\(stamp)-\(index).\(ext)"))
            } catch {
                log.error("photo_attachment_load_failed")
                continue
            }
        }
        return attachments
    }

    @MainActor
    public static func fileAttachment(from url: URL) -> PendingAttachment? {
        let scoped = url.startAccessingSecurityScopedResource()
        defer {
            if scoped { url.stopAccessingSecurityScopedResource() }
        }
        guard let data = try? Data(contentsOf: url) else { return nil }
        let mime = UTType(filenameExtension: url.pathExtension)?.preferredMIMEType
            ?? "application/octet-stream"
        return fitted(data: data, contentType: mime, filename: url.lastPathComponent)
    }

    private static func fitted(data: Data, contentType: String, filename: String) -> PendingAttachment {
        let fitted = ImageDownsampler.ensureFits(data: data, contentType: contentType, filename: filename)
        return PendingAttachment(filename: fitted.filename, contentType: fitted.contentType, data: fitted.data)
    }
}
#endif
