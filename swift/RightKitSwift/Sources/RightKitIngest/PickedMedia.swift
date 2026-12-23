#if os(iOS)
import PhotosUI
import SwiftUI
import UniformTypeIdentifiers

extension PhotosPickerItem {
    /// The item's bytes and the extension that routes it to OCR or transcription: its own type's,
    /// else `mov` for a movie and `jpg` for anything else. Nil when it cannot be loaded.
    public func loadImportedMedia() async -> (data: Data, fileExtension: String)? {
        guard let data = try? await loadTransferable(type: Data.self) else { return nil }
        let ext = supportedContentTypes.first?.preferredFilenameExtension
            ?? (supportedContentTypes.first?.conforms(to: .movie) == true ? "mov" : "jpg")
        return (data, ext)
    }
}
#endif
