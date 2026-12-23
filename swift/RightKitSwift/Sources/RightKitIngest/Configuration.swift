import Foundation

/// Why an ingestion step failed, or which piece of user text is being asked for. The host supplies the wording.
public enum IngestText: Sendable, Equatable {
    // Extraction failures.
    case invalidArticleURL
    case fetchFailed(Int)
    case notText
    case invalidPostURL
    case loginWall
    case postDidNotLoad
    case noSlides
    case capturedPostUnavailable
    case capturedAccountPrivate
    case capturedPostAgeGated
    case pagePostUnavailable
    case pageAccountPrivate
    case pagePostAgeGated
    case unreadableImage
    case unreadableDocument
    case emptyDocument
    case pageLoadTimedOut
    case navigationBlocked
    // Media and transcription failures.
    case invalidMediaURL
    case noDecodableAudioStream
    case mediaDownloadFailed(Int)
    case noTranscriptionEngine
    case speechModelMissing
    case noAudioTrack
    case decodeFailed(String)
    // Job and queue text.
    case unsupportedOnDevice(JobKind)
    case unsupportedFileType(String)
    case missingImportedFile
    case importFailed(String)
    case modelInstallFailed(String)
    case remoteQueued
    case remoteRunning
    case remoteFailed
    case remoteDone
    // Captured and exported text.
    case captionSection(String)
    case slideSection(number: Int, text: String)
    case untitledHeading
    case fallbackFileName
    case markdownSource(String)
    case markdownDate(String)
    case markdownEngine(String)
}

/// A failed step, carrying the host's wording for it.
public struct IngestError: LocalizedError, Sendable, Equatable {
    public let reason: IngestText
    public let message: String

    public init(reason: IngestText, message: String) {
        self.reason = reason
        self.message = message
    }

    public var errorDescription: String? { message }
}

/// Everything the host app names: groups, folders, keys, the URL policy, diagnostics and user text.
public struct IngestConfiguration: Sendable {
    /// App Group whose defaults persist the engine choice; nil uses the standard defaults.
    public var settingsAppGroupID: String?
    /// Defaults key of the persisted engine choice.
    public var engineDefaultsKey: String
    /// App Group shared by the apps that reuse one installed speech model.
    public var sharedModelGroupID: String
    /// Folder of the shared models inside that App Group container.
    public var sharedModelSubpath: String
    /// Directory name of the installed model.
    public var modelDirectoryName: String
    /// Entries that must all exist for the model to count as present.
    public var requiredModelEntries: [String]
    /// This app's own model folder.
    public var localModelRoot: URL
    /// Applied to every outbound page load, each redirect and each WebView navigation.
    public var isAllowedURL: @Sendable (URL) -> Bool
    /// Diagnostics sink: event name and fields.
    public var record: @Sendable (String, [String: String]) -> Void
    public var text: @Sendable (IngestText) -> String

    public init(
        settingsAppGroupID: String?,
        engineDefaultsKey: String,
        sharedModelGroupID: String,
        sharedModelSubpath: String,
        modelDirectoryName: String,
        requiredModelEntries: [String],
        localModelRoot: URL,
        isAllowedURL: @escaping @Sendable (URL) -> Bool,
        record: @escaping @Sendable (String, [String: String]) -> Void,
        text: @escaping @Sendable (IngestText) -> String
    ) {
        self.settingsAppGroupID = settingsAppGroupID
        self.engineDefaultsKey = engineDefaultsKey
        self.sharedModelGroupID = sharedModelGroupID
        self.sharedModelSubpath = sharedModelSubpath
        self.modelDirectoryName = modelDirectoryName
        self.requiredModelEntries = requiredModelEntries
        self.localModelRoot = localModelRoot
        self.isAllowedURL = isAllowedURL
        self.record = record
        self.text = text
    }

    public func error(_ reason: IngestText) -> IngestError {
        IngestError(reason: reason, message: text(reason))
    }
}
