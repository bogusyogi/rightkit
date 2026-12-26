import Foundation
import RightKitFS
import Testing
@testable import RightKitIngest

private func configuration() -> IngestConfiguration {
    IngestConfiguration(
        sharedModelGroupID: "group.invalid", sharedModelSubpath: "models", modelDirectoryName: "model",
        requiredModelEntries: [], localModelRoot: FileManager.default.temporaryDirectory,
        isAllowedURL: { _ in false }, record: { _, _ in }, text: { "\($0)" }
    )
}

@Test @MainActor func aTranscriptOfTheRemovedAppleEngineStillLoads() throws {
    let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
    defer { try? FileManager.default.removeItem(at: folder) }
    let id = UUID()
    let entry = folder.appendingPathComponent("artifacts/\(id.uuidString)", isDirectory: true)
    try FileManager.default.createDirectory(at: entry, withIntermediateDirectories: true)
    let record = """
        {"asrEngine":"apple","createdAt":"2026-10-01T10:00:00Z","id":"\(id.uuidString)","kind":"local_file",\
        "sourceInput":"a.m4a","title":"Talk"}
        """
    try Data(record.utf8).write(to: entry.appendingPathComponent("artifact.json"))
    try Data("words".utf8).write(to: entry.appendingPathComponent("text.txt"))

    let store = ArtifactStore(root: try RightKitAppRoot(root: folder, name: "Test"))
    #expect(store.loadState == .loaded)
    let artifact = try #require(store.artifact(id: id))
    #expect(artifact.asrEngine == .apple)
    #expect(store.text(for: artifact) == "words")
}

@Test func speechWithoutTheModelSaysSo() async {
    await #expect(throws: IngestError(reason: .speechModelMissing, message: "speechModelMissing")) {
        _ = try await MediaTranscriber.extract(
            fileURL: URL(fileURLWithPath: "/a.m4a"), context: JobContext(parakeetModel: nil), configuration: configuration()
        )
    }
}

// QueueStore is the phone's queue.
#if canImport(UIKit) && !os(watchOS)
@Test @MainActor func aSharedFileWithALongNameIsStoredAndReportedSo() throws {
    let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
    defer { try? FileManager.default.removeItem(at: folder) }
    let root = try RightKitAppRoot(root: folder, name: "Test")
    let store = QueueStore(root: root, artifacts: ArtifactStore(root: root), configuration: configuration()) { _ in nil }
    let source = folder.appendingPathComponent("staged.m4a")
    try Data("audio".utf8).write(to: source)

    #expect(store.addImportedFile(at: source, originalName: String(repeating: "n", count: 240) + ".m4a"))
    #expect(store.jobs.first?.importedFileName?.hasSuffix(".m4a") == true)
    #expect(!store.addImportedFile(at: folder.appendingPathComponent("gone.m4a")))
}

@Test @MainActor func aSharedFileTheQueueCannotStoreLeavesNothingBehind() throws {
    let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
    defer { try? FileManager.default.removeItem(at: folder) }
    let root = try RightKitAppRoot(root: folder, name: "Test")
    let store = QueueStore(root: root, artifacts: ArtifactStore(root: root), configuration: configuration()) { _ in nil }
    let source = folder.appendingPathComponent("staged.m4a")
    try Data("audio".utf8).write(to: source)
    // A folder where queue.json belongs makes every write of the queue fail.
    try FileManager.default.createDirectory(at: store.queueFileURL, withIntermediateDirectories: true)

    #expect(!store.addImportedFile(at: source))
    #expect(!store.addImportedFile(at: source))
    #expect(store.jobs.isEmpty)
    #expect(try FileManager.default.contentsOfDirectory(atPath: store.importsDirectory.path).isEmpty)
    #expect(FileManager.default.fileExists(atPath: source.path))
}
#endif
