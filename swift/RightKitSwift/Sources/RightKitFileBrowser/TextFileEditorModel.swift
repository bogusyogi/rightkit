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
        let result: Result<String, EditorIOError> = await Task.detached(priority: .userInitiated) {
            do {
                return .success(try String(contentsOf: url, encoding: .utf8))
            } catch {
                return .failure(EditorIOError(message: error.localizedDescription))
            }
        }.value

        guard !Task.isCancelled else { return }
        isLoading = false
        switch result {
        case let .success(source):
            self.source = source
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
        let url = fileURL
        let source = source
        let result: Result<Void, EditorIOError> = await Task.detached(priority: .userInitiated) {
            do {
                try source.write(to: url, atomically: true, encoding: .utf8)
                return .success(())
            } catch {
                return .failure(EditorIOError(message: error.localizedDescription))
            }
        }.value

        guard !Task.isCancelled else {
            isSaving = false
            return
        }
        isSaving = false
        if case let .failure(failure) = result {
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
