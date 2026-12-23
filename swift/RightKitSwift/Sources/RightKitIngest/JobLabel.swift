import Foundation

/// A readable name for a job from its input, for a job that has no title yet.
public enum JobLabel {
    /// Path segments that carry no meaning as a label because the identifying
    /// part lives elsewhere: YouTube keeps the video id in the query string,
    /// so `/watch` has "watch" as its last path component.
    private static let uninformativeSlugs: Set<String> = [
        "watch", "index", "p", "reel", "reels", "status", "video", "post", "share", "embed", "v",
    ]

    public static func label(for job: Job) -> String {
        if let title = job.title, !title.isEmpty { return title }
        return label(forInput: job.input)
    }

    /// The host and a readable last path segment, the bare host when that segment says
    /// nothing, or the input itself when it is not a URL.
    public static func label(forInput input: String) -> String {
        guard let url = URL(string: input), let host = url.host, !host.isEmpty else { return input }
        let trimmedHost = host.hasPrefix("www.") ? String(host.dropFirst(4)) : host

        guard let slug = url.pathComponents.last(where: { $0 != "/" && !$0.isEmpty }),
              !uninformativeSlugs.contains(slug.lowercased()),
              slug.count > 2
        else { return trimmedHost }

        let readable = slug
            .replacingOccurrences(of: "_", with: " ")
            .replacingOccurrences(of: "-", with: " ")
        return "\(trimmedHost) — \(readable)"
    }
}
