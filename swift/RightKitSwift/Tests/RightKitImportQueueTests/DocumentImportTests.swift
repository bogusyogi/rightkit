import Foundation
import RightKitStore
import Testing
@testable import RightKitImportQueue

@Test func documentImportFilesTextAndRejectsBlank() async throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: directory) }
    let library = TranscriptFileLibrary(configuration: TranscriptLibraryConfiguration(
        directory: directory, fileName: "library.json", audioDirectoryName: "Audio",
        defaultSource: "phone", didMutate: Notification.Name("test.did-mutate"), markdownTitle: "History",
        dedupeDoneKey: "test.dedupe", dedupeSource: "Watch", deviceID: { "this-device" }))
    let url = directory.appendingPathComponent("note.txt")
    try Data("note text".utf8).write(to: url)
    let record = try await DocumentImport.importDocument(from: url, metadata: ["importState": "queued"], into: library)
    #expect(record.text == "note text")
    #expect(record.source == "document_import")
    #expect(record.metadata["importState"] == "queued")
    await #expect(throws: DocumentTextError.noText) {
        try await DocumentImport.importDocument(from: url, into: library, extract: { _ in "  \n" })
    }
    #expect(library.all().count == 1)
}
