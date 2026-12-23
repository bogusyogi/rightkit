import Foundation

/// The audio stream the host's resolver chose for a hosted video.
public struct RemoteAudioStream: Sendable {
    public var url: URL
    /// Read after the download finishes.
    public var title: @Sendable () async -> String?

    public init(url: URL, title: @escaping @Sendable () async -> String?) {
        self.url = url
        self.title = title
    }
}

/// Picks an AAC (m4a) audio-only stream for a `youtube` job; nil when the video has none.
public typealias RemoteAudioResolver = @Sendable (URL) async throws -> RemoteAudioStream?

/// Resolves a remote media job to a local audio file the transcriber can
/// read. Hosted video goes through the host's stream resolver; direct media
/// URLs (podcast enclosures, CDN clips) are a plain download.
enum MediaURLExtractor {
    struct FetchedAudio: Sendable {
        let fileURL: URL
        let title: String?
    }

    static func fetchAudio(
        for kind: JobKind,
        input: String,
        resolver: RemoteAudioResolver,
        configuration: IngestConfiguration
    ) async throws -> FetchedAudio {
        guard let url = URL(string: input) else { throw configuration.error(.invalidMediaURL) }
        switch kind {
        case .youtube:
            return try await fetchHostedAudio(url: url, resolver: resolver, configuration: configuration)
        default:
            let ext = url.pathExtension.isEmpty ? "mp3" : url.pathExtension
            let file = try await download(url, fileExtension: ext, configuration: configuration)
            return FetchedAudio(fileURL: file, title: url.lastPathComponent)
        }
    }

    private static func fetchHostedAudio(
        url: URL,
        resolver: RemoteAudioResolver,
        configuration: IngestConfiguration
    ) async throws -> FetchedAudio {
        guard let audio = try await resolver(url) else {
            throw configuration.error(.noDecodableAudioStream)
        }
        let file = try await download(audio.url, fileExtension: "m4a", configuration: configuration)
        let title = await audio.title()
        return FetchedAudio(fileURL: file, title: title)
    }

    private static func download(_ url: URL, fileExtension: String, configuration: IngestConfiguration) async throws -> URL {
        let (temporary, response) = try await URLSession.shared.download(from: url)
        if let http = response as? HTTPURLResponse, !(200..<300).contains(http.statusCode) {
            try? FileManager.default.removeItem(at: temporary)
            throw configuration.error(.mediaDownloadFailed(http.statusCode))
        }
        let destination = FileManager.default.temporaryDirectory
            .appendingPathComponent("media-\(UUID().uuidString).\(fileExtension)")
        try FileManager.default.moveItem(at: temporary, to: destination)
        return destination
    }
}
