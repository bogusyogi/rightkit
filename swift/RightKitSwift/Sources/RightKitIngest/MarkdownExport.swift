import CoreTransferable
import Foundation
import UniformTypeIdentifiers

/// A result as a Markdown file, built only from what the library already
/// stores, with a minimal front section (title, source, date, engine when ASR
/// produced the text) above the text.
public struct MarkdownExport: Transferable, Sendable {
    public var title: String
    public var sourceInput: String
    public var createdAt: Date
    public var engineName: String?
    public var text: String
    private let configuration: IngestConfiguration

    public init(artifact: Artifact, text: String, engineName: String?, configuration: IngestConfiguration) {
        self.configuration = configuration
        self.title = artifact.title
        self.sourceInput = artifact.sourceInput
        self.createdAt = artifact.createdAt
        self.engineName = engineName
        self.text = text
    }

    public static let markdownType = UTType("net.daringfireball.markdown") ?? .plainText

    public var markdown: String {
        let heading = title.components(separatedBy: .newlines).joined(separator: " ")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        // A local-file job's input is its picked path; only a URL is a useful source line.
        // Pasted text has no source: its input is the whole paste.
        let isURL = URL(string: sourceInput)?.scheme?.hasPrefix("http") == true
        let isSingleLine = sourceInput.rangeOfCharacter(from: .newlines) == nil
        var lines = ["# \(heading.isEmpty ? configuration.text(.untitledHeading) : heading)", ""]
        if isURL {
            lines.append(configuration.text(.markdownSource(sourceInput)))
        } else if isSingleLine, sourceInput.hasPrefix("/") || sourceInput.hasPrefix("file:") {
            lines.append(configuration.text(.markdownSource((sourceInput as NSString).lastPathComponent)))
        }
        lines.append(configuration.text(.markdownDate(createdAt.formatted(.iso8601.year().month().day()))))
        if let engineName { lines.append(configuration.text(.markdownEngine(engineName))) }
        lines.append(contentsOf: ["", "---", "", text.trimmingCharacters(in: .whitespacesAndNewlines), ""])
        return lines.joined(separator: "\n")
    }

    /// File-name-safe stem from the title.
    public var fileName: String {
        let cleaned = title.components(separatedBy: CharacterSet(charactersIn: "/\\:*?\"<>|\n\r")).joined(separator: " ")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        return String((cleaned.isEmpty ? configuration.text(.fallbackFileName) : cleaned).prefix(60))
    }

    public static var transferRepresentation: some TransferRepresentation {
        FileRepresentation(exportedContentType: markdownType) { export in
            let directory = FileManager.default.temporaryDirectory
                .appendingPathComponent("md-export-\(UUID().uuidString)", isDirectory: true)
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            let url = directory.appendingPathComponent("\(export.fileName).md")
            try Data(export.markdown.utf8).write(to: url, options: .atomic)
            return SentTransferredFile(url)
        }
    }
}
