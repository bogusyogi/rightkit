#if os(iOS)
import Foundation
import Observation
import QuickLook
import SwiftUI
import UIKit
import UniformTypeIdentifiers

/// Decodes an image attachment, or writes any other into a private temporary folder for Quick Look.
@MainActor
@Observable
public final class AttachmentPreviewModel {
    public private(set) var image: UIImage?
    public private(set) var file: URL?
    public private(set) var failure: String?
    @ObservationIgnored private var directory: URL?

    public init() {}

    public func load(_ attachment: PendingAttachment, fallbackName: String) {
        guard file == nil, directory == nil, image == nil else { return }
        if attachment.isImage, let decoded = UIImage(data: attachment.data) {
            image = decoded
            return
        }
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        directory = folder
        do {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            file = try attachment.writePreviewFile(in: folder, fallbackName: fallbackName)
        } catch { failure = error.localizedDescription }
    }

    /// Removes the temporary folder and the copy inside it.
    public func discard() {
        if let directory { try? FileManager.default.removeItem(at: directory) }
    }
}

public struct AttachmentQuickLook: UIViewControllerRepresentable {
    private let file: URL

    public init(file: URL) {
        self.file = file
    }

    public func makeCoordinator() -> Coordinator { Coordinator(file: file) }

    public func makeUIViewController(context: Context) -> QLPreviewController {
        let view = QLPreviewController()
        view.dataSource = context.coordinator
        return view
    }

    public func updateUIViewController(_ view: QLPreviewController, context: Context) {}

    public final class Coordinator: NSObject, QLPreviewControllerDataSource {
        private let file: URL
        init(file: URL) { self.file = file }
        public func numberOfPreviewItems(in controller: QLPreviewController) -> Int { 1 }
        public func previewController(_ controller: QLPreviewController, previewItemAt index: Int) -> any QLPreviewItem {
            file as NSURL
        }
    }
}

/// Picks any number of files, as copies unless `asCopy` is false; cancelling answers with an empty list.
public struct AttachmentDocumentPicker: UIViewControllerRepresentable {
    private let contentTypes: [UTType]
    private let asCopy: Bool
    private let showsFileExtensions: Bool
    private let completion: ([URL]) -> Void

    public init(
        contentTypes: [UTType] = [.item], asCopy: Bool = true, showsFileExtensions: Bool = false,
        completion: @escaping ([URL]) -> Void
    ) {
        self.contentTypes = contentTypes
        self.asCopy = asCopy
        self.showsFileExtensions = showsFileExtensions
        self.completion = completion
    }

    public func makeCoordinator() -> Coordinator { Coordinator(completion: completion) }

    public func makeUIViewController(context: Context) -> UIDocumentPickerViewController {
        let picker = UIDocumentPickerViewController(forOpeningContentTypes: contentTypes, asCopy: asCopy)
        picker.allowsMultipleSelection = true
        picker.shouldShowFileExtensions = showsFileExtensions
        picker.delegate = context.coordinator
        return picker
    }

    public func updateUIViewController(_ controller: UIDocumentPickerViewController, context: Context) {}

    public final class Coordinator: NSObject, UIDocumentPickerDelegate {
        private let completion: ([URL]) -> Void
        init(completion: @escaping ([URL]) -> Void) { self.completion = completion }
        public func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) {
            completion(urls)
        }
        public func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) { completion([]) }
    }
}

/// Saves a copy of a file where the user chooses. `finished` hears whether it was saved, so a host can
/// keep the file after a cancelled export.
public struct FileExportPicker: UIViewControllerRepresentable {
    private let file: URL
    private let finished: (Bool) -> Void

    public init(file: URL, finished: @escaping (Bool) -> Void) {
        self.file = file
        self.finished = finished
    }

    public func makeCoordinator() -> Coordinator { Coordinator(finished: finished) }

    public func makeUIViewController(context: Context) -> UIDocumentPickerViewController {
        let picker = UIDocumentPickerViewController(forExporting: [file], asCopy: true)
        picker.delegate = context.coordinator
        return picker
    }

    public func updateUIViewController(_ controller: UIDocumentPickerViewController, context: Context) {}

    public final class Coordinator: NSObject, UIDocumentPickerDelegate {
        private let finished: (Bool) -> Void
        init(finished: @escaping (Bool) -> Void) { self.finished = finished }
        public func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) {
            finished(true)
        }
        public func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) { finished(false) }
    }
}
#endif
