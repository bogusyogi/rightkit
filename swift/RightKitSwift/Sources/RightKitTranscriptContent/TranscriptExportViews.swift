#if os(iOS)
import SwiftUI
import UIKit

public struct RightKitTranscriptActivityShareSheet: UIViewControllerRepresentable {
    public let items: [Any]

    public init(items: [Any]) {
        self.items = items
    }

    public func makeUIViewController(context: Context) -> UIActivityViewController {
        UIActivityViewController(activityItems: items, applicationActivities: nil)
    }

    public func updateUIViewController(
        _ controller: UIActivityViewController,
        context: Context
    ) {}
}

/// Words shown by the export menu. The defaults are neutral.
public struct RightKitTranscriptExportMenuLabels: Sendable {
    public var markdown: String
    public var json: String
    public var menu: String
    public var hint: String
    public var failureTitle: String
    public var dismiss: String

    public init(
        markdown: String = "Share as Markdown",
        json: String = "Share as JSON",
        menu: String = "Share transcript",
        hint: String = "Choose Markdown or JSON",
        failureTitle: String = "Couldn't export transcript",
        dismiss: String = "OK"
    ) {
        self.markdown = markdown
        self.json = json
        self.menu = menu
        self.hint = hint
        self.failureTitle = failureTitle
        self.dismiss = dismiss
    }
}

public struct RightKitTranscriptExportMenu: View {
    private let input: any RightKitTranscriptExportInput
    private let writer: RightKitTranscriptExportWriter
    @State private var shareFile: RightKitTranscriptShareFile?
    @State private var exportFailure: ExportFailure?
    @State private var exportInProgress = false
    private let labels: RightKitTranscriptExportMenuLabels
    private let words: RightKitTranscriptExportWords

    public init(
        input: any RightKitTranscriptExportInput,
        directory: URL = FileManager.default.temporaryDirectory,
        fileManager: FileManager = .default,
        labels: RightKitTranscriptExportMenuLabels = .init(),
        words: RightKitTranscriptExportWords = .init()
    ) {
        self.input = input
        self.labels = labels
        self.words = words
        writer = RightKitTranscriptExportWriter(directory: directory, fileManager: fileManager)
    }

    public var body: some View {
        Menu {
            Button {
                export(.markdown)
            } label: {
                Label(labels.markdown, systemImage: "doc.text")
            }
            .disabled(exportInProgress)

            Button {
                export(.json)
            } label: {
                Label(labels.json, systemImage: "curlybraces")
            }
            .disabled(exportInProgress)
        } label: {
            Image(systemName: "square.and.arrow.up")
        }
        .disabled(exportInProgress)
        .accessibilityLabel(labels.menu)
        .accessibilityHint(labels.hint)
        .sheet(item: $shareFile) { file in
            RightKitTranscriptActivityShareSheet(items: [file.url])
        }
        .alert(item: $exportFailure) { failure in
            Alert(
                title: Text(labels.failureTitle),
                message: Text(failure.message),
                dismissButton: .default(Text(labels.dismiss))
            )
        }
    }

    private func export(_ format: RightKitTranscriptExportFormat) {
        exportFailure = nil
        exportInProgress = true
        defer { exportInProgress = false }
        do {
            shareFile = try writer.write(input: input, format: format, words: words)
        } catch {
            exportFailure = ExportFailure(message: error.localizedDescription)
        }
    }

    private struct ExportFailure: Identifiable {
        let message: String

        var id: String { message }
    }
}
#endif
