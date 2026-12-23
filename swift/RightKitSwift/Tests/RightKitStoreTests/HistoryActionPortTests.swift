import Foundation
import Testing
@testable import RightKitStore

@Test func storedSourcesNormalise() {
    #expect(TranscriptDeviceSource(storedValue: " Watch ") == .watch)
    #expect(TranscriptDeviceSource(storedValue: "macOS") == .mac)
    #expect(TranscriptDeviceSource(storedValue: "desktop") == .mac)
    #expect(TranscriptDeviceSource(storedValue: "import") == .iPhone)
    #expect(TranscriptRow(text: "t", createdAt: Date(), source: .mac).isReadOnly)
}

@Test func exportWritesAZIPAndRefusesAnEmptySelection() async throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: directory) }
    let library = TranscriptFileLibrary(configuration: TranscriptLibraryConfiguration(
        directory: directory, fileName: "library.json", audioDirectoryName: "Audio",
        defaultSource: "phone", didMutate: Notification.Name("test.did-mutate"), markdownTitle: "History",
        dedupeDoneKey: "test.dedupe", dedupeSource: "Watch", deviceID: { "this-device" }))
    let record = try library.upsert(text: "hello", source: "iPhone")
    let url = try library.writeZIP([record], filenamePrefix: "Export", directory: directory)
    #expect(url.lastPathComponent.hasPrefix("Export-"))
    #expect(FileManager.default.fileExists(atPath: url.path))
    #expect(throws: TranscriptExportError.noRecords) { try library.writeZIP([], filenamePrefix: "Export") }
    #expect(await library.exportZIPFile(ids: [], filenamePrefix: "Export") == nil)
}

@Test func searchWaitsAndDeletionSourcesAreNamed() async {
    #expect(await SearchDebounce.settled("", delay: 60_000_000_000) == "")
    #expect(await SearchDebounce.settled("a", delay: 1) == "a")
    let cancelled = Task { await SearchDebounce.settled("a", delay: 60_000_000_000) }
    cancelled.cancel()
    #expect(await cancelled.value == nil)
    #expect(TranscriptDeletionRequest.single(id: UUID()).traceSource == "history_row")
}

@Test func recordingAgeAndDuration() {
    let text = RecordingAgeText(minutes: { "\($0)m" }, hours: { "\($0)h" }, days: { "\($0)d" })
    let now = Date(timeIntervalSince1970: 1_000_000)
    #expect(text.age(now.addingTimeInterval(30), now: now) == "0m")
    #expect(text.age(now.addingTimeInterval(-3599), now: now) == "59m")
    #expect(text.age(now.addingTimeInterval(-7200), now: now) == "2h")
    #expect(text.age(now.addingTimeInterval(-172_800), now: now) == "2d")
    #expect(RecordingAgeText.duration(65.9) == "1:05")
    #expect(RecordingAgeText.duration(-1) == "0:00")
}
