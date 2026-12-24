import Foundation
import Observation
#if os(iOS)
import UIKit
#endif

/// Copying a received item, and the short-lived mark on the one just copied.
@MainActor @Observable
public final class CopiedMark {
    public private(set) var id: String?

    public init() {}

    /// The host owns the clipboard: `text` writes a string, `image` writes the picture at a file and
    /// returns false when it cannot read it. A file is not copied.
    public func copy(_ entry: ReceivedEntry, text: (String) -> Void, image: (URL) -> Bool) {
        switch entry.item.kind {
        case .text:
            text(entry.text ?? "")
        case .image:
            guard image(entry.file) else { return }
        case .file:
            return
        }
        id = entry.id
        let copied = entry.id
        Task {
            try? await Task.sleep(for: .seconds(1.5))
            if id == copied { id = nil }
        }
    }
}

#if os(iOS)
extension CopiedMark {
    /// Copies to the general pasteboard.
    public func copy(_ entry: ReceivedEntry) {
        copy(entry, text: { UIPasteboard.general.string = $0 }, image: { file in
            guard let image = UIImage(contentsOfFile: file.path) else { return false }
            UIPasteboard.general.image = image
            return true
        })
    }
}
#endif
