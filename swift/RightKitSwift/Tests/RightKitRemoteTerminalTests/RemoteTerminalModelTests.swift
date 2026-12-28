import Foundation
import Testing
@testable import RightKitRemoteTerminal

@MainActor
private final class RecordingChannel: RemoteTerminalChannel {
    var closed = false
    func events() -> AsyncStream<RemoteTerminalEvent> { AsyncStream { $0.finish() } }
    func send(_ data: Data) async throws {}
    func resize(cols: Int, rows: Int) {}
    func close() { closed = true }
}

/// Answers `open` only when the test says so.
@MainActor
private final class SlowTransport: RemoteTerminalTransport {
    let channel = RecordingChannel()
    private var waiting: CheckedContinuation<Void, Never>?
    var opening: Bool { waiting != nil }
    var supportsSessions: Bool { false }
    var userName = "owner"
    var trustedHostKey: RemoteTerminalHostKey? { nil }
    func publicKey() async throws -> String { "" }
    func presentedHostKey() async throws -> RemoteTerminalHostKey { RemoteTerminalHostKey(key: "", fingerprint: "") }
    func trust(_ key: RemoteTerminalHostKey) throws {}
    func forgetHostKey() throws {}
    func sessions() async throws -> [String] { [] }
    func open(_ what: RemoteTerminalOpen, cols: Int, rows: Int) async throws -> any RemoteTerminalChannel {
        await withCheckedContinuation { waiting = $0 }
        return channel
    }
    func answer() {
        waiting?.resume()
        waiting = nil
    }
}

@MainActor
@Test func aTerminalThatArrivesAfterTheScreenClosedIsClosed() async {
    let transport = SlowTransport()
    let model = RemoteTerminalModel(transport: transport)
    let opening = Task { await model.newShell(named: "phone") }
    while !transport.opening { await Task.yield() }
    model.close()
    transport.answer()
    await opening.value
    #expect(transport.channel.closed)
    #expect(model.phase != .terminal)
}
