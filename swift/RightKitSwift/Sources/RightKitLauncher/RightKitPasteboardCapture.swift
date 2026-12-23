import Foundation

/// What a pasteboard holds, judged from its type names, and whether a history should keep it.
public enum RightKitPasteboardCapture {
    public enum Shape: Equatable, Sendable {
        case text, rich, image, file
    }

    public struct Options: Sendable {
        /// Any of these types on the pasteboard means it is not kept.
        public var blockedTypes: Set<String>
        public var files: Bool
        public var images: Bool
        /// Off keeps rich text as plain text.
        public var rich: Bool

        public init(blockedTypes: Set<String>, files: Bool, images: Bool, rich: Bool) {
            self.blockedTypes = blockedTypes
            self.files = files
            self.images = images
            self.rich = rich
        }
    }

    /// Markers that password managers and clipboard tools set on values that must not be kept.
    public static let privateTypes: Set<String> = [
        "org.nspasteboard.ConcealedType", "org.nspasteboard.TransientType",
        "de.petermaurer.TransientPasteboardType", "com.typeit4me.clipping",
        "Pasteboard generator type", "com.agilebits.onepassword",
    ]

    public static func shape(types: Set<String>, options: Options) -> Shape? {
        guard types.isDisjoint(with: options.blockedTypes) else { return nil }
        let hasText = types.contains("public.utf8-plain-text") || types.contains("NSStringPboardType")
        let formatted = types.contains("public.html") || types.contains("public.rtf")
        if types.contains("public.file-url") { return options.files ? .file : nil }
        if types.contains("public.png") || types.contains("public.tiff") {
            if hasText && formatted { return options.rich ? .rich : .text }
            return options.images ? .image : nil
        }
        guard hasText else { return nil }
        return formatted && options.rich ? .rich : .text
    }
}
