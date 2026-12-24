import Foundation

/// The character references of HTML text.
public enum RightKitHTMLEntities {
    public static func decode(_ text: String) -> String {
        var output = text
        // Numeric entities first — sites escape ordinary characters this way
        // (Threads ships "@" as "&#064;"), and a named-only table leaves the
        // raw escape sitting in the extracted text.
        output = replacingMatches(of: "&#([0-9]{1,7});", in: output) { digits in
            UInt32(digits).flatMap(Unicode.Scalar.init).map(String.init)
        }
        output = replacingMatches(of: "&#[xX]([0-9a-fA-F]{1,6});", in: output) { hex in
            UInt32(hex, radix: 16).flatMap(Unicode.Scalar.init).map(String.init)
        }

        let entities: [(String, String)] = [
            ("&nbsp;", " "), ("&lt;", "<"), ("&gt;", ">"),
            ("&quot;", "\""), ("&apos;", "'"), ("&rsquo;", "\u{2019}"),
            ("&lsquo;", "\u{2018}"), ("&rdquo;", "\u{201D}"), ("&ldquo;", "\u{201C}"),
            ("&mdash;", "\u{2014}"), ("&ndash;", "\u{2013}"), ("&hellip;", "\u{2026}"),
            // &amp; last: decoding it earlier would turn "&amp;lt;" into "<".
            ("&amp;", "&"),
        ]
        for (entity, character) in entities {
            output = output.replacingOccurrences(of: entity, with: character)
        }
        return output
    }

    /// Regex replace where the replacement is computed from capture group 1.
    private static func replacingMatches(
        of pattern: String,
        in text: String,
        transform: (String) -> String?
    ) -> String {
        guard let regex = try? NSRegularExpression(pattern: pattern) else { return text }
        var output = text
        let matches = regex.matches(in: text, range: NSRange(text.startIndex..., in: text))
        // Reverse order keeps earlier ranges valid as we splice.
        for match in matches.reversed() {
            guard match.numberOfRanges > 1,
                  let full = Range(match.range, in: output),
                  let captured = Range(match.range(at: 1), in: output),
                  let replacement = transform(String(output[captured])) else { continue }
            output.replaceSubrange(full, with: replacement)
        }
        return output
    }
}
