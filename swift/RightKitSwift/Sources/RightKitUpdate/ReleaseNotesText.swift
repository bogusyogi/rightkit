import Foundation
import RightKitPresentation

public enum ReleaseNotesText {
    /// HTML release notes as one line of plain text.
    public static func plain(_ html: String) -> String {
        let text = html.replacingOccurrences(of: "<[^>]+>", with: " ", options: .regularExpression)
        return RightKitHTMLEntities.decode(text)
            .replacingOccurrences(of: "\\s+", with: " ", options: .regularExpression)
            .trimmingCharacters(in: .whitespacesAndNewlines)
    }
}
