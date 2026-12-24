import CoreTransferable
import Foundation
import PhotosUI
import SwiftUI
import UniformTypeIdentifiers

/// A picked photo or video, copied into a temporary folder of its own until it is sent.
public struct PickedMedia: Transferable, Sendable {
    public let url: URL

    public static var transferRepresentation: some TransferRepresentation {
        FileRepresentation(importedContentType: .movie) { try copy($0.file) }
        FileRepresentation(importedContentType: .image) { try copy($0.file) }
    }

    private static var outgoing: URL {
        FileManager.default.temporaryDirectory.appendingPathComponent("Outgoing", isDirectory: true)
    }

    public static func discardLeftovers() {
        try? FileManager.default.removeItem(at: outgoing)
    }

    private static func copy(_ source: URL) throws -> PickedMedia {
        let folder = outgoing.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let target = folder.appendingPathComponent(source.lastPathComponent)
        try FileManager.default.copyItem(at: source, to: target)
        return PickedMedia(url: target)
    }

    public static func discard(_ urls: [URL]) {
        for url in urls { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
    }

    /// The temporary copy of a picked item, or nil when it holds neither a photo nor a video.
    public static func load(_ item: PhotosPickerItem) async throws -> URL? {
        try await item.loadTransferable(type: PickedMedia.self)?.url
    }
}

extension SendJob {
    public func sendPhotos(_ items: [PhotosPickerItem], to computer: Computer, client: any SendClient) {
        sendLoaded(items, to: computer, client: client,
                   load: { try await PickedMedia.load($0) },
                   discard: { PickedMedia.discard($0) })
    }
}
