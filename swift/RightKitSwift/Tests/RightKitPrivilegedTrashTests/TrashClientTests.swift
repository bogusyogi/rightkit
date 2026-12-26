#if os(macOS)
import XCTest
@testable import RightKitPrivilegedTrash

/// The client against a stand-in helper in this process, over a real XPC connection.
final class TrashClientTests: XCTestCase {
    private final class Helper: NSObject, NSXPCListenerDelegate, RightKitTrashServiceProtocol, @unchecked Sendable {
        private let rows: [[String: String]]?
        /// A reply that is never called has to be kept, or XPC reports the call as failed.
        private var unanswered: [([[String: String]]) -> Void] = []

        init(rows: [[String: String]]?) { self.rows = rows }

        func listener(_ listener: NSXPCListener, shouldAcceptNewConnection connection: NSXPCConnection) -> Bool {
            connection.exportedInterface = NSXPCInterface(with: RightKitTrashServiceProtocol.self)
            connection.exportedObject = self
            connection.resume()
            return true
        }

        func moveToTrash(paths: [String], forUser uid: UInt32, reply: @escaping ([[String: String]]) -> Void) {
            if let rows { reply(rows) } else { unanswered.append(reply) }
        }
    }

    private func send(to helper: Helper, timeout: TimeInterval) async -> RightKitTrashClient.Outcome {
        let listener = NSXPCListener.anonymous()
        listener.delegate = helper
        listener.resume()
        // The listener holds its delegate weakly.
        defer { withExtendedLifetime(helper) { listener.invalidate() } }
        let connection = NSXPCConnection(listenerEndpoint: listener.endpoint)
        return await RightKitTrashClient.send(["/a", "/b"], over: connection, timeout: timeout)
    }

    func testAnAnswerNamesWhatWasMoved() async {
        let helper = Helper(rows: [["path": "/a", "status": "moved"], ["path": "/b", "status": "refused"]])

        let outcome = await send(to: helper, timeout: 10)

        XCTAssertEqual(outcome, .answered(moved: ["/a"]))
    }

    func testNoAnswerInTimeIsUnknownNotNothingMoved() async {
        let outcome = await send(to: Helper(rows: nil), timeout: 0.2)

        XCTAssertEqual(outcome, .unknownStillRunning)
    }
}
#endif
