import Foundation
import XCTest
@testable import RightKitSpeech

private final class ScriptedStream: KeywordSpotterStream {
    let keyword: String
    private var accepted = 0
    private var pendingDecode = false

    init(keyword: String) { self.keyword = keyword }

    func accept(_: UnsafePointer<Float>?, count: Int32) -> Bool {
        accepted += Int(count)
        pendingDecode = true
        return true
    }

    func readiness() -> Int32 { pendingDecode ? 1 : 0 }

    func decode() -> Bool {
        pendingDecode = false
        return true
    }

    func resultJSON() -> Data? {
        Data(#"{"keyword":"@\#(keyword)","timestamps":[0.0,"0.5"]}"#.utf8)
    }
}

final class KeywordCascadeTests: XCTestCase {
    private func cascade(confirming: String) throws -> KeywordCascade {
        try KeywordCascade(
            configuration: KeywordCascadeConfiguration(wakeKeyword: "WAKE", commandKeywords: ["GO"]),
            makeWakeStream: { ScriptedStream(keyword: "WAKE") },
            makeConfirmStream: { ScriptedStream(keyword: confirming) })
    }

    func testConfirmedCommandIsReportedOnceUntilReset() throws {
        let cascade = try cascade(confirming: "GO")
        let audio = [Float](repeating: 0, count: 1_600)
        XCTAssertEqual(cascade.consume(audio), KeywordCascadeHit(command: "GO", wakeStartSample: 0))
        XCTAssertNil(cascade.consume(audio))
        cascade.reset()
        XCTAssertNotNil(cascade.consume(audio))
    }

    func testUnlistedKeywordIsNotACommand() throws {
        let cascade = try cascade(confirming: "OTHER")
        XCTAssertNil(cascade.consume([Float](repeating: 0, count: 1_600)))
    }

    func testMissingWakeStreamFailsInit() {
        XCTAssertThrowsError(try KeywordCascade(
            configuration: KeywordCascadeConfiguration(wakeKeyword: "WAKE", commandKeywords: []),
            makeWakeStream: { nil },
            makeConfirmStream: { nil }))
    }
}
