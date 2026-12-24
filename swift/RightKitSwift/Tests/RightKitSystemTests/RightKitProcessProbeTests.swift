#if os(macOS)
import XCTest

@testable import RightKitSystem

final class RightKitProcessProbeTests: XCTestCase {
    func testOnlyAPositivePidIsAccepted() {
        XCTAssertEqual(RightKitProcessProbe.pid(in: ["p", "--pid", "12"]), 12)
        XCTAssertNil(RightKitProcessProbe.pid(in: ["p", "--pid", "0"]))
        XCTAssertNil(RightKitProcessProbe.pid(in: ["p", "--pid"]))
        XCTAssertEqual(RightKitProcessProbe.run(arguments: ["p"], program: "p", kind: "k"), 2)
    }

    func testEachFailureHasItsStatusAndExitCode() {
        func report(_ failure: RightKitProcessSample.Failure) -> (body: [String: Any], exitCode: Int32) {
            RightKitProcessProbe.report(pid: 5, .failure(failure))
        }
        let time = RightKitProcessSample.StartTime(sec: 1, usec: 2)
        XCTAssertEqual(report(.vanished).exitCode, 1)
        XCTAssertEqual(report(.vanished).body["status"] as? String, "vanished")
        XCTAssertEqual(report(.reused(before: time, after: time)).exitCode, 3)
        XCTAssertEqual(report(.reused(before: time, after: time)).body["status"] as? String, "pid_reused")
        XCTAssertEqual(report(.unavailable("why")).body["reason"] as? String, "why")
    }

    func testTheLineNamesItsKindWithSortedKeys() {
        XCTAssertEqual(
            RightKitProcessProbe.line(["status": "vanished", "pid": 5], kind: "k"),
            #"{"kind":"k","pid":5,"schema_version":1,"status":"vanished"}"#)
    }

    func testTheOwnProcessIsSampled() {
        let report = RightKitProcessProbe.report(
            pid: getpid(), Result { try RightKitProcessSample.read(pid: getpid()) })
        XCTAssertEqual(report.exitCode, 0)
        XCTAssertEqual(report.body["status"] as? String, "ok")
    }
}
#endif
