import SwiftUI

/// Picks a brand face by name, with a system fallback when the host names none.
public enum RightKitBrandFont {
    /// The first non-nil name, or nil when there is none or it is empty.
    public static func name(_ candidates: [String?]) -> String? {
        guard let name = candidates.compactMap({ $0 }).first, !name.isEmpty else { return nil }
        return name
    }

    /// `candidates` are PostScript names in order of preference (the weight, then regular, say).
    public static func font(
        _ candidates: [String?], size: CGFloat, relativeTo style: Font.TextStyle, fallback: Font
    ) -> Font {
        guard let name = name(candidates) else { return fallback }
        return .custom(name, size: size, relativeTo: style)
    }
}
