import Foundation

/// Wire-parity mirror of the desktop job kind. Raw values match the desktop wire strings so artifacts and
/// diagnostics stay comparable across platforms.
public enum JobKind: String, Codable, CaseIterable, Sendable {
    case instagramReel = "reel"
    case instagramPostMaybe = "instagram_post"
    case carousel
    case youtube
    case tiktok
    case threads
    case facebook
    case videoUrl = "video_url"
    case mediaUrl = "media_url"
    case article
    case localFile = "local_file"
    /// Pasted or received plain text: stored as a finished result as-is, no extraction.
    case text
    case unknown

    /// Kinds whose ingestion still needs the desktop pipeline. Handled
    /// natively on iOS instead:
    ///  * `youtube` / `mediaUrl` — the host's stream resolver or a
    ///    plain download, then AVFoundation decode + on-device ASR.
    ///  * `threads` — text posts read through the WKWebView render (Threads
    ///    is JS-rendered, so a plain fetch returns an empty shell).
    ///  * `carousel` / `instagramPostMaybe` — public posts captured through
    ///    the same WebView (screenshot → Next → OCR). Cookies are the
    ///    desktop's fallback for private/age-gated posts, not its normal
    ///    path, so public carousels need no auth; walled ones are detected
    ///    and refused.
    ///  * `article` / `localFile` — fetch/readability and the local extractors.
    /// What's left needs per-platform video extractors that don't exist on
    /// iOS. They stay classified so the error names the real reason.
    public var needsDesktopPipeline: Bool {
        switch self {
        case .instagramReel, .tiktok, .facebook, .videoUrl:
            return true
        case .youtube, .mediaUrl, .article, .threads,
             .carousel, .instagramPostMaybe, .localFile, .text, .unknown:
            return false
        }
    }
}

/// Mirror of the desktop `Stage`. `downloading` covers the article fetch.
public enum JobStage: String, Codable, Sendable {
    case queued, detecting, downloading, transcribing, writing, done, error, cancelled
    /// Handed to the user's Mac as a CloudKit QueueRequest; the phone
    /// waits for the transcript to sync back. Not re-run on relaunch.
    case queuedOnMac = "queued_on_mac"

    /// Stages a user can still stop.
    public var isCancellable: Bool {
        switch self {
        case .queued, .detecting, .downloading, .transcribing, .writing, .queuedOnMac: return true
        case .done, .error, .cancelled: return false
        }
    }

    /// Stages a user can run again.
    public var isRetryable: Bool { self == .error || self == .cancelled }
}

public struct Job: Identifiable, Codable, Sendable, Equatable, Hashable {
    public let id: UUID
    public let input: String
    public var kind: JobKind
    public var stage: JobStage
    public var pct: Double
    public var title: String?
    public var error: String?
    public var createdAt: Date
    /// Set when the job finishes and its output lands in the library.
    public var artifactID: UUID?
    /// Files imported via the file picker arrive security-scoped; the app
    /// copies them into its container and stores the container-relative
    /// filename here (survives relaunch, unlike a scoped URL).
    public var importedFileName: String?
    /// CloudKit QueueRequest id while `stage == .queuedOnMac`.
    public var macRequestID: String?
    /// Latest Mac-side status text ("Running on Mac"…), display only.
    public var macDetail: String?

    public init(input: String, kind: JobKind, importedFileName: String? = nil) {
        self.id = UUID()
        self.input = input
        self.kind = kind
        self.stage = .queued
        self.pct = 0
        self.createdAt = Date()
        self.importedFileName = importedFileName
    }
}

public struct JobOutcome: Sendable {
    public var title: String
    public var text: String
    public var kind: JobKind
    public var sourceInput: String
    /// Set only when an ASR engine produced the text.
    public var asrEngine: ASREngine?

    public init(title: String, text: String, kind: JobKind, sourceInput: String, asrEngine: ASREngine? = nil) {
        self.title = title
        self.text = text
        self.kind = kind
        self.sourceInput = sourceInput
        self.asrEngine = asrEngine
    }
}

/// Everything a job needs from app state, resolved once at dispatch.
public struct JobContext: Sendable {
    public var asrEngine: ASREngine
    public var parakeetModel: URL?
    /// The host's platform transcriber for `ASREngine.apple`; nil where it cannot run.
    public var appleTranscriber: (@Sendable (URL) async throws -> String)?

    public init(
        asrEngine: ASREngine,
        parakeetModel: URL?,
        appleTranscriber: (@Sendable (URL) async throws -> String)?
    ) {
        self.asrEngine = asrEngine
        self.parakeetModel = parakeetModel
        self.appleTranscriber = appleTranscriber
    }
}

extension JSONEncoder {
    public static var ingestStable: JSONEncoder {
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        encoder.outputFormatting = [.sortedKeys]
        return encoder
    }
}

extension JSONDecoder {
    public static var ingestStable: JSONDecoder {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        return decoder
    }
}
