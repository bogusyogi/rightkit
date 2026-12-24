#if os(macOS)
import CryptoKit
import RightKitSystem
import XCTest

@testable import RightKitEngineClient

@MainActor
final class RightKitHubSupervisorTests: XCTestCase {
    private let retired = RightKitHubSupervisorEvent.retiredCopies(retired: 0, forced: 0)

    func testASpawnedHubGetsTheFlagsThatApply() {
        let flags = RightKitHubSupervisor.Flags(
            background: "--bg", ownerPipe: "--pipe", engineExpected: "--engine", owned: "--owned", tied: "--tied")
        XCTAssertEqual(
            flags.spawn(["--bg"], ownerChannel: true, expectsEngine: true), ["--bg", "--pipe", "--engine", "--owned"])
        XCTAssertEqual(flags.spawn(["--section", "a"], ownerChannel: false, expectsEngine: false),
                       ["--section", "a", "--owned"])
    }

    func testAHubThatCannotReadTheAgreementIsNotStartedAgain() async throws {
        let hub = try HubFixture("cat >/dev/null\necho \"$@\" > \"$OUT\"\nexit 79")
        defer { hub.remove() }
        hub.supervisor.launchInBackground()
        try await hub.wait { hub.events.count == 2 }
        XCTAssertEqual(hub.events, [retired, .refusedForGood(code: 79)])
        XCTAssertEqual(hub.supervisor.status, "latched: no agreement")
        XCTAssertEqual(try hub.output(), "--bg --pipe --owned\n")
    }

    func testACrashingHubBacksOffThenLatchesUntilRetried() async throws {
        let hub = try HubFixture("cat >/dev/null\nexit 1")
        defer { hub.remove() }
        hub.supervisor.launchInBackground()
        try await hub.wait { hub.events.count == 2 }
        for exits in 2...5 {
            XCTAssertTrue(hub.supervisor.open(show: hub.show, arguments: []))
            try await hub.wait { hub.events.count == exits + 1 }
        }
        let reason = "exited 5 times in 60 s (last status 1)"
        XCTAssertEqual(hub.events, [
            retired,
            .respawnScheduled(exits: 1, code: 1, delay: 1),
            .respawnScheduled(exits: 2, code: 1, delay: 2),
            .respawnScheduled(exits: 3, code: 1, delay: 4),
            .respawnScheduled(exits: 4, code: 1, delay: 8),
            .latched(reason: reason, exits: 5, code: 1),
        ])
        XCTAssertEqual(hub.supervisor.status, "latched: \(reason)")
        hub.supervisor.retry()
        try await hub.wait { hub.events.count == 8 }
        XCTAssertEqual(Array(hub.events.suffix(2)),
                       [.retried(latched: true), .respawnScheduled(exits: 1, code: 1, delay: 1)])
    }

    func testAHubThatCannotBeSpawnedIsOpenedThroughTheSystemAfterTheFailureIsCounted() async throws {
        let hub = try HubFixture("", interpreter: "/nonexistent/interpreter")
        defer { hub.remove() }
        var opened: [[String]] = []
        var eventsWhenOpened = 0
        hub.supervisor.openThroughSystem = { _, extra in
            opened.append(extra)
            eventsWhenOpened = hub.events.count
        }
        hub.supervisor.launchInBackground()
        try await hub.wait { !opened.isEmpty }
        XCTAssertEqual(hub.events, [retired, .respawnScheduled(exits: 1, code: -1, delay: 1)])
        XCTAssertEqual(opened, [["--tied"]])
        XCTAssertEqual(eventsWhenOpened, 2)
    }

    func testAStalledHubIsStoppedAndCountedButAnotherWritersBeatLeavesItRunning() async throws {
        let hub = try HubFixture("cat >/dev/null\necho $$ > \"$OUT\"\nexec /bin/sleep 30")
        defer { hub.remove() }
        hub.supervisor.launchInBackground()
        try await hub.wait { (try? hub.output())?.hasSuffix("\n") == true }
        let pid = try XCTUnwrap(pid_t(hub.output().trimmingCharacters(in: .whitespacesAndNewlines)))
        hub.supervisor.act(on: .writtenByOther(age: 100, writer: 1, child: pid))
        XCTAssertTrue(hub.supervisor.isRunning)
        hub.supervisor.act(on: .stalled(age: 120, pid: pid))
        try await hub.wait { hub.events.count == 4 }
        XCTAssertEqual(hub.events, [
            retired,
            .chatBeatByOther(age: 100, writer: 1, hub: pid),
            .chatStalled(age: 120),
            .respawnScheduled(exits: 1, code: -1, delay: 1),
        ])
    }

    func testTheKeyGivenToAHubOpensItsCommandsOnlyWhileItRuns() async throws {
        let hub = try HubFixture(Self.takeKey + "while [ ! -e \"$OUT.stop\" ]; do /bin/sleep 0.02; done\nexit 79")
        defer { hub.remove() }
        hub.supervisor.launchInBackground()
        let key = try await hub.takenKey()
        XCTAssertEqual(key.count, 32)
        let first = hub.supervisor.openOwnerCommand(envelope(counter: 1, key: key))
        XCTAssertEqual(first?["command"] as? String, "quit")
        try hub.stop()
        try await hub.wait { hub.events.count == 2 }
        XCTAssertEqual(hub.events, [retired, .refusedForGood(code: 79)])
        XCTAssertNil(hub.supervisor.openOwnerCommand(envelope(counter: 2, key: key)))
        XCTAssertFalse(hub.supervisor.owner.holdsKey)
    }

    func testAHubOpenedThroughTheSystemAfterASpawnFailureHasNoUsableKey() async throws {
        let hub = try HubFixture(Self.takeKey + "printf '#!/nonexistent/interpreter\\n' > \"$0\"; exit 1")
        defer { hub.remove() }
        var opened: [[String]] = []
        hub.supervisor.openThroughSystem = { _, extra in opened.append(extra) }
        hub.supervisor.launchInBackground()
        let key = try await hub.takenKey()
        try await hub.wait { hub.events.count == 2 }
        XCTAssertTrue(hub.supervisor.open(show: hub.show, arguments: []))
        try await hub.wait { !opened.isEmpty }
        XCTAssertEqual(opened, [["--tied"]])
        XCTAssertFalse(hub.supervisor.owner.holdsPendingKey)
        XCTAssertFalse(hub.supervisor.owner.holdsKey)
        XCTAssertNil(hub.supervisor.openOwnerCommand(envelope(counter: 1, key: key)))
    }

    func testAKeyTheHubDidNotTakeIsReportedAndNotUsed() async throws {
        let hub = try HubFixture(Self.takeKey + "exec /bin/sleep 30")
        defer { hub.remove() }
        let prepare = hub.supervisor.child.prepareProcess
        hub.supervisor.child.prepareProcess = { process in
            prepare?(process)
            guard let input = process.standardInput as? Pipe else { return XCTFail("no owner channel") }
            let readOnly = open("/dev/null", O_RDONLY)
            dup2(readOnly, input.fileHandleForWriting.fileDescriptor)
            close(readOnly)
        }
        hub.supervisor.launchInBackground()
        try await hub.wait { (try? hub.output()) != nil }
        XCTAssertEqual(try hub.output(), "")
        XCTAssertEqual(hub.events, [retired, .handOverFailed])
        XCTAssertFalse(hub.supervisor.owner.holdsKey)
        XCTAssertFalse(hub.supervisor.owner.holdsPendingKey)
    }

    /// Writes what the hub got on its standard input to `$OUT`, whole or not at all.
    private static let takeKey = "/bin/cat > \"$OUT.part\"\n/bin/mv \"$OUT.part\" \"$OUT\"\n"

    private func envelope(counter: UInt64, key: Data) -> [String: Any] {
        let text = #"{"command":"quit"}"#
        let ts = UInt64(Date().timeIntervalSince1970 * 1000)
        let message = HubOwnerMessage.bytes(domain: "test.hub.command", counter: counter, ts: ts, text: text)
        let mac = HMAC<SHA256>.authenticationCode(for: message, using: SymmetricKey(data: key))
        return ["signed": text, "counter": counter, "ts": ts, "mac": mac.map { String(format: "%02x", $0) }.joined()]
    }
}

/// A supervisor over a shell script in a throwaway app folder, with names no other process has.
@MainActor
private final class HubFixture {
    let show = "test.show.\(UUID().uuidString)"
    private(set) var events: [RightKitHubSupervisorEvent] = []
    private(set) var supervisor: RightKitHubSupervisor!
    private let root = FileManager.default.temporaryDirectory
        .appendingPathComponent("hub-supervisor-\(UUID().uuidString)")

    init(_ script: String, interpreter: String = "/bin/sh") throws {
        let name = "hub-\(UUID().uuidString)"
        let app = root.appendingPathComponent("\(name).app")
        let executable = app.appendingPathComponent("Contents/MacOS/\(name)")
        try FileManager.default.createDirectory(
            at: executable.deletingLastPathComponent(), withIntermediateDirectories: true)
        try "#!\(interpreter)\n\(script)\n".write(to: executable, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: executable.path)
        let out = root.appendingPathComponent("out").path
        supervisor = RightKitHubSupervisor(
            RightKitHubSupervisor.Configuration(
                bundleIdentifier: "test.\(name)", embeddedApp: app, executableName: name,
                executableSuffix: "Helpers/\(name).app/Contents/MacOS/\(name)", executable: executable,
                logsDirectory: nil, ownerDomain: "test.hub.command",
                flags: RightKitHubSupervisor.Flags(
                    background: "--bg", ownerPipe: "--pipe", engineExpected: "--engine", owned: "--owned",
                    tied: "--tied"),
                health: RightKitHubHealth(
                    chatBeat: root.appendingPathComponent("beat"),
                    sharingState: root.appendingPathComponent("sharing"),
                    engineRecord: root.appendingPathComponent("engine"), hubSuffix: name),
                refusedReason: "no agreement", environment: { ["OUT": out] }, expectsEngine: { false }),
            note: { [weak self] in self?.events.append($0) })
    }

    func output() throws -> String {
        try String(contentsOf: root.appendingPathComponent("out"), encoding: .utf8)
    }

    /// The key the hub read from its standard input.
    func takenKey() async throws -> Data {
        try await wait { (try? output()) != nil }
        let hex = try output()
        return try XCTUnwrap(HubOwnerMessage.bytes(hex: hex))
    }

    func stop() throws {
        try Data().write(to: root.appendingPathComponent("out.stop"))
    }

    func wait(
        until condition: () -> Bool, file: StaticString = #filePath, line: UInt = #line
    ) async throws {
        for _ in 0..<500 where !condition() { try await Task.sleep(nanoseconds: 20_000_000) }
        XCTAssertTrue(condition(), file: file, line: line)
    }

    func remove() {
        supervisor.terminate()
        try? FileManager.default.removeItem(at: root)
    }
}
#endif
