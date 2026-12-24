import AVFoundation
import Foundation
import Testing
@testable import RightKitWatchBridge

struct WatchCaptureLengthTests {
    private let delivery = WatchRecordingDelivery()

    @Test func aFullRecordingIsKeptAndThePhoneTakesItsLength() {
        let length = WatchCaptureLength(file: 600.032, clock: 600.4)
        #expect(!length.isTooShort(minimum: delivery.minimumDuration))
        #expect(length.reported(maximum: delivery.maximumDuration) == 600)
    }

    @Test func aFileThatMayHoldSoundIsNeverTooShort() {
        #expect(!WatchCaptureLength(file: nil, clock: 40).isTooShort(minimum: 1.5))
        #expect(!WatchCaptureLength(file: 0, clock: 40).isTooShort(minimum: 1.5))
        #expect(!WatchCaptureLength(file: 40, clock: 0).isTooShort(minimum: 1.5))
        #expect(WatchCaptureLength(file: nil, clock: 40).reported(maximum: 600) == 40)
    }

    @Test func anAccidentalTapIsTooShort() {
        #expect(WatchCaptureLength(file: 0.4, clock: 0.5).isTooShort(minimum: 1.5))
        #expect(WatchCaptureLength(file: nil, clock: -3).isTooShort(minimum: 1.5))
    }

    @Test func theLengthIsReadFromTheFile() throws {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("rk-watch-\(UUID().uuidString).m4a")
        defer { try? FileManager.default.removeItem(at: url) }
        #expect(WatchCaptureLength.seconds(in: url) == nil)
        let format = try #require(AVAudioFormat(standardFormatWithSampleRate: 16_000, channels: 1))
        let buffer = try #require(AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 32_000))
        buffer.frameLength = 32_000
        try writeAAC(buffer, to: url)
        let seconds = try #require(WatchCaptureLength.seconds(in: url))
        #expect(abs(seconds - 2) < 0.3)
    }

    @Test func aRecordingStillRunningWhenTheAppEndedIsSentOnceItCanBeRead() throws {
        let suite = NSTemporaryDirectory() + "rk-watch-length-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        let documents = URL(fileURLWithPath: suite, isDirectory: true)
        defer {
            defaults.removePersistentDomain(forName: suite)
            try? FileManager.default.removeItem(at: documents)
        }
        let library = WatchCaptureLibrary(defaults: defaults, documents: documents)
        let journal = WatchCaptureJournal(defaults: defaults)
        let whole = WatchFinalizationRecord(id: UUID(), fileName: "whole.m4a", startedAt: Date(), duration: 0)
        let cut = WatchFinalizationRecord(id: UUID(), fileName: "cut.m4a", startedAt: Date(), duration: 0)
        journal.savePendingFinalization(whole)
        journal.savePendingFinalization(cut)
        let format = try #require(AVAudioFormat(standardFormatWithSampleRate: 16_000, channels: 1))
        let buffer = try #require(AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 32_000))
        buffer.frameLength = 32_000
        try writeAAC(buffer, to: try library.directory().appendingPathComponent(whole.fileName))
        let cutURL = try library.directory().appendingPathComponent(cut.fileName)
        try Data([1, 2, 3]).write(to: cutURL)

        var recordings: [WatchCaptureRecording] = []
        var queued: [UUID] = []
        library.recover(into: &recordings, enqueue: { recording, _ in queued.append(recording.id) }, record: { _, _ in })
        #expect(queued == [whole.id])
        #expect(abs(try #require(recordings.first).duration - 2) < 0.3)
        #expect(journal.latestRecordingID() == whole.id.uuidString)
        #expect(journal.loadPendingFinalizations().map(\.id) == [cut.id])
        #expect(FileManager.default.fileExists(atPath: cutURL.path))
    }

    /// The file is complete once the writer is released.
    private func writeAAC(_ buffer: AVAudioPCMBuffer, to url: URL) throws {
        let file = try AVAudioFile(forWriting: url, settings: [
            AVFormatIDKey: kAudioFormatMPEG4AAC, AVSampleRateKey: 16_000, AVNumberOfChannelsKey: 1,
        ])
        try file.write(from: buffer)
    }
}
