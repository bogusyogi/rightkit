import Foundation

public struct RightKitTranscriptShareFile: Identifiable, Sendable {
    public let url: URL
    public let contentType: String

    public var id: String { url.path }

    public init(url: URL, contentType: String) {
        self.url = url
        self.contentType = contentType
    }
}

public enum RightKitTranscriptExportWriterError: Error, LocalizedError, Sendable {
    case emptyFilename

    public var errorDescription: String? {
        switch self {
        case .emptyFilename: return "The transcript export did not include a filename."
        }
    }
}

public struct RightKitTranscriptExportWriter {
    public let directory: URL
    private let fileManager: FileManager

    public init(
        directory: URL = FileManager.default.temporaryDirectory,
        fileManager: FileManager = .default
    ) {
        self.directory = directory
        self.fileManager = fileManager
    }

    @discardableResult
    public func write(
        input: any RightKitTranscriptExportInput,
        format: RightKitTranscriptExportFormat,
        words: RightKitTranscriptExportWords = .init()
    ) throws -> RightKitTranscriptShareFile {
        let artifact = try RightKitTranscriptExportFormatter.artifact(from: input, format: format, words: words)
        let filename = URL(fileURLWithPath: artifact.filename).lastPathComponent
        guard !filename.isEmpty, filename != ".", filename != ".." else {
            throw RightKitTranscriptExportWriterError.emptyFilename
        }

        if !fileManager.fileExists(atPath: directory.path) {
            try fileManager.createDirectory(at: directory, withIntermediateDirectories: true)
        }
        let url = directory.appendingPathComponent(filename, isDirectory: false)
        try artifact.data.write(to: url, options: .atomic)
        return RightKitTranscriptShareFile(url: url, contentType: artifact.contentType)
    }
}
