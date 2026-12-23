import Foundation
import SwiftUI

extension CodeHighlighting {
    /// `code` with each highlighted span painted in the colour the host gives its token.
    public static func attributed(
        _ code: String,
        language: String?,
        color: (CodeToken) -> Color
    ) -> AttributedString {
        var attributed = AttributedString(code)
        for span in spans(in: code, language: language) {
            guard let attrRange = Range(span.range, in: attributed) else { continue }
            attributed[attrRange].foregroundColor = color(span.token)
        }
        return attributed
    }
}
