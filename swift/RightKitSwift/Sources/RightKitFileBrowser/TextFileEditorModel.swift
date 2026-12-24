import Foundation
import Observation

public protocol CodeEditorLanguageService: Sendable {
    func diagnostics(for source: String, fileURL: URL) async throws -> [CodeEditorDiagnostic]
}

public struct CodeEditorDiagnostic: Equatable, Identifiable, Sendable {
    public enum Severity: String, Equatable, Sendable {
        case error
        case warning
        case information
    }

    public let id: UUID
    public let message: String
    public let line: Int?
    public let severity: Severity

    public init(
        id: UUID = UUID(),
        message: String,
        line: Int? = nil,
        severity: Severity
    ) {
        self.id = id
        self.message = message
        self.line = line
        self.severity = severity
    }
}

private struct EditorIOError: Error, Sendable {
    let message: String
}

private struct EditorFile: Sendable {
    let source: String
    let data: Data
}

/// The file on disk is compared with what was opened. When something else changed it meanwhile, it stays as it is and
/// the text goes to a copy beside it.
private func saveEditorText(_ data: Data, to url: URL, opened: Data?) throws -> URL {
    let files = FileManager.default
    guard files.fileExists(atPath: url.path), try Data(contentsOf: url) != opened else {
        try data.write(to: url, options: .atomic)
        return url
    }
    let folder = url.deletingLastPathComponent()
    let name = url.deletingPathExtension().lastPathComponent
    var number = 1
    while true {
        let copyName = number == 1 ? "\(name) (edited copy)" : "\(name) (edited copy \(number))"
        var copy = folder.appendingPathComponent(copyName)
        if !url.pathExtension.isEmpty { copy.appendPathExtension(url.pathExtension) }
        do {
            try data.write(to: copy, options: .withoutOverwriting)
            return copy
        } catch CocoaError.fileWriteFileExists {
            number += 1
        }
    }
}

@MainActor
@Observable
public final class TextFileEditorModel {
    public let fileURL: URL
    public let languageService: (any CodeEditorLanguageService)?
    public var source = ""
    public var isLoading = true
    public var isSaving = false
    public var isRefreshingDiagnostics = false
    public var loadError: String?
    public var saveError: String?
    public var diagnosticsError: String?
    public var diagnostics: [CodeEditorDiagnostic] = []
    /// Set when the file changed on disk while it was open: the text is saved here, and the file was left alone.
    public private(set) var savedCopyURL: URL?
    /// The bytes last read from, or written to, the file that a save goes to.
    private var opened: Data?

    public init(fileURL: URL, languageService: (any CodeEditorLanguageService)?) {
        self.fileURL = fileURL
        self.languageService = languageService
    }

    public func edit(_ text: String) {
        source = text
        saveError = nil
        diagnostics = []
        diagnosticsError = nil
    }

    public func load() async {
        isLoading = true
        loadError = nil
        let url = fileURL
        let result: Result<EditorFile, EditorIOError> = await Task.detached(priority: .userInitiated) {
            do {
                let data = try Data(contentsOf: url)
                guard let source = String(data: data, encoding: .utf8) else {
                    throw CocoaError(.fileReadInapplicableStringEncoding)
                }
                return .success(EditorFile(source: source, data: data))
            } catch {
                return .failure(EditorIOError(message: error.localizedDescription))
            }
        }.value

        guard !Task.isCancelled else { return }
        isLoading = false
        switch result {
        case let .success(file):
            source = file.source
            opened = file.data
            savedCopyURL = nil
            saveError = nil
            diagnostics = []
            diagnosticsError = nil
        case let .failure(failure):
            loadError = failure.message
        }
    }

    public func save() async {
        guard !isSaving else { return }
        isSaving = true
        saveError = nil
        let url = savedCopyURL ?? fileURL
        let data = Data(source.utf8)
        let opened = opened
        let result: Result<URL, EditorIOError> = await Task.detached(priority: .userInitiated) {
            do {
                return .success(try saveEditorText(data, to: url, opened: opened))
            } catch {
                return .failure(EditorIOError(message: error.localizedDescription))
            }
        }.value

        isSaving = false
        switch result {
        case let .success(savedURL):
            self.opened = data
            guard savedURL != fileURL else { return }
            savedCopyURL = savedURL
            saveError = "\(fileURL.lastPathComponent) changed after you opened it and was not replaced. "
                + "Your text is saved as \(savedURL.lastPathComponent)."
        case let .failure(failure):
            saveError = failure.message
        }
    }

    public func refreshDiagnostics() async {
        guard let languageService else { return }
        isRefreshingDiagnostics = true
        diagnosticsError = nil
        let source = source
        do {
            diagnostics = try await languageService.diagnostics(for: source, fileURL: fileURL)
        } catch {
            diagnostics = []
            diagnosticsError = error.localizedDescription
        }
        isRefreshingDiagnostics = false
    }
}

extension TextFileEditorModel {
    public var canRefreshDiagnostics: Bool { !isLoading && !isRefreshingDiagnostics }
    public var canSave: Bool { !isLoading && !isSaving && loadError == nil }
}
