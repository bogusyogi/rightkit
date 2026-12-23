import XCTest
@testable import RightKitWatchBridge

private enum Mode: String { case sent, fallback }

@MainActor
final class WatchPrepareOrderTests: XCTestCase {
    func testTheModeIsChosenAfterTheDecodeAndBeforeThePolish() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let session = WatchTranscriptionSession<WatchPreparedTranscript<String>>(
            storage: WatchRecordingStorage(
                root: root,
                keys: WatchRecordingStorageKeys(
                    manifest: "m", processed: "p", terminal: "t", terminalReasons: "r",
                    retryCounts: "c", lastError: "e")),
            modelRequiredMessage: "model", notSavedMessage: "saved",
            isNoSpeech: { _ in false },
            prepare: { _, _, _ in throw CancellationError() },
            commit: { _, _ in true },
            report: { _ in })
        let record = WatchReceivedRecording(
            id: "id", fileName: "f", receivedAt: Date(timeIntervalSince1970: 1),
            metadataFileName: "m", startedAt: nil)
        for (metadata, expected) in [(["modeId": "sent"], Mode.sent), ([:], Mode.fallback)] {
            var log: [String] = []
            let prepared = try await session.prepare(
                record, metadata: metadata, modeKey: "modeId",
                transcribe: { log.append("decode"); return " words " },
                text: { $0 },
                isModelRequired: { _ in false },
                takeModelWait: { 0 },
                emptyTranscript: CancellationError(),
                fallbackMode: { log.append("fallback"); return Mode.fallback },
                polish: { text, mode in log.append("polish:\(mode.rawValue)"); return text.uppercased() },
                engine: { _ in (engine: "engine", name: "name") })
            XCTAssertEqual(prepared.text, "words")
            XCTAssertEqual(prepared.polishedText, "WORDS")
            XCTAssertEqual(
                log, expected == .sent ? ["decode", "polish:sent"] : ["decode", "fallback", "polish:fallback"])
        }
        XCTAssertEqual(record.transcriptSessionID, "watch-id")
        XCTAssertEqual(record.transcriptDate, record.receivedAt)
    }
}
