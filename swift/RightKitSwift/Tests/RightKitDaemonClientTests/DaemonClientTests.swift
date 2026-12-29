import Foundation
import Testing
@testable import RightKitDaemonClient

@Suite struct DaemonClientTests {
    @Test func sseParserDecodesFramesCommentsMultilineDataAndCRLF() throws {
        var parser = SSEParser()
        let raw = ": keepalive\r\nid: 7\r\nevent: job.updated\r\ndata: {\"a\":1}\r\ndata:  second\r\nignored: x\r\n\r\n"
        // Feed one byte at a time to exercise incremental chunk reassembly.
        var frames: [SSEFrame] = []
        for byte in raw.utf8 {
            frames.append(contentsOf: try parser.feed(CollectionOfOne(byte)))
        }
        #expect(frames == [SSEFrame(id: 7, event: "job.updated", data: "{\"a\":1}\n second")])
    }

    @Test func sseParserDropsDatalessFramesAndNonNumericIDs() throws {
        var parser = SSEParser()
        let stream = """
        id: 1
        event: empty

        id: not-a-number
        event: resync
        data: {"next":42}


        """
        let frames = try parser.feed(stream.utf8)
        #expect(frames == [SSEFrame(id: nil, event: "resync", data: "{\"next\":42}")])
    }

    @Test func sseParserRejectsOversizedLine() {
        var parser = SSEParser()
        let oversized = [UInt8](repeating: 0x61, count: SSEParser.maxLineBytes + 1)
        #expect(throws: SSEError.lineTooLong) {
            _ = try parser.feed(oversized)
        }
    }

    @Test func replayCursorAdmitsStrictlyIncreasingSequencesOnly() {
        var cursor = ReplayCursor()
        #expect(cursor.last == nil)
        let admitted1 = cursor.admit(5)
        #expect(admitted1)
        #expect(cursor.last == 5)
        let admitted2 = cursor.admit(5)
        #expect(!admitted2)
        let admitted3 = cursor.admit(3)
        #expect(!admitted3)
        #expect(cursor.last == 5)
        let admitted4 = cursor.admit(6)
        #expect(admitted4)
        #expect(cursor.last == 6)
    }

    @Test func replayConfigurationBackoffDoublesCapsAndFloors() {
        let config = ReplayConfiguration(port: 9000, token: "tok", path: "/events", backoffInitial: 0.25, backoffMax: 2.0)
        #expect(config.backoff(afterFailures: -3) == 0.25)
        #expect(config.backoff(afterFailures: 0) == 0.25)
        #expect(config.backoff(afterFailures: 1) == 0.5)
        #expect(config.backoff(afterFailures: 2) == 1.0)
        #expect(config.backoff(afterFailures: 3) == 2.0)
        #expect(config.backoff(afterFailures: 1000) == 2.0)

        let tiny = ReplayConfiguration(port: 9000, token: "tok", path: "/events", backoffInitial: 0, backoffMax: 10)
        #expect(tiny.backoff(afterFailures: 0) == 0.001)
    }

    #if canImport(Darwin)
    @Test func daemonWakeNameValidationRejectsUnsafeAndOversizedNames() {
        #expect(DaemonWake.isValidName("a"))
        #expect(DaemonWake.isValidName("daemon-worker-1"))
        #expect(DaemonWake.isValidName(String(repeating: "a", count: DaemonWake.maxNameLength)))

        #expect(!DaemonWake.isValidName(""))
        #expect(!DaemonWake.isValidName("Daemon"))
        #expect(!DaemonWake.isValidName("a_b"))
        #expect(!DaemonWake.isValidName("../escape"))
        #expect(!DaemonWake.isValidName(String(repeating: "a", count: DaemonWake.maxNameLength + 1)))

        #expect(throws: DaemonWakeError.invalidName("BAD")) {
            _ = try DaemonWake.post(suiteRoot: "/tmp/suite", name: "BAD")
        }
        #expect(throws: DaemonWakeError.invalidName("BAD")) {
            _ = try DaemonWake.listen(suiteRoot: "/tmp/suite", name: "BAD")
        }
    }

    @Test func daemonWakePostWakesListenerAndCoalescesMultiplePosts() throws {
        let suiteRoot = "/tmp/rk-wake-test-\(UUID().uuidString)"
        let name = "wake-test"
        let dir = DaemonWake.directory(suiteRoot: suiteRoot, name: name)
        defer { try? FileManager.default.removeItem(at: dir) }

        // Posting before any listener exists returns 0 without creating sockets.
        #expect(try DaemonWake.post(suiteRoot: suiteRoot, name: name) == 0)

        let listener = try DaemonWake.listen(suiteRoot: suiteRoot, name: name)
        #expect(try DaemonWake.post(suiteRoot: suiteRoot, name: name) == 1)
        #expect(try DaemonWake.post(suiteRoot: suiteRoot, name: name) == 1)

        // Two posts already completed synchronously via sendto and coalesce into a single wake.
        #expect(try listener.wait(timeout: 30))
        #expect(try !listener.wait(timeout: 0.001))
    }

    @Test func daemonWakeEnsureDirectoryFailsClosedOnRegularFileAndGroupWritableDir() throws {
        let base = FileManager.default.temporaryDirectory
            .appendingPathComponent("rk-wake-sec-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: base, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: base) }

        let fileInsteadOfDir = base.appendingPathComponent("not-a-dir")
        try Data("x".utf8).write(to: fileInsteadOfDir)
        #expect(throws: DaemonWakeError.insecureDirectory(fileInsteadOfDir.path)) {
            try DaemonWake.ensureDirectory(fileInsteadOfDir)
        }

        let writableDir = base.appendingPathComponent("too-open", isDirectory: true)
        try FileManager.default.createDirectory(at: writableDir, withIntermediateDirectories: false)
        try FileManager.default.setAttributes([.posixPermissions: 0o777], ofItemAtPath: writableDir.path)
        #expect(throws: DaemonWakeError.insecureDirectory(writableDir.path)) {
            try DaemonWake.ensureDirectory(writableDir)
        }
    }
    #endif
}
