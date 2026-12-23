import Foundation
import XCTest
@testable import RightKitSpeech

private final class Calls: @unchecked Sendable {
    var events: [String] = []
}

private struct Paid: Error {}

private func fakeLibrary(_ calls: Calls, failing file: String? = nil) -> KeywordSpotterLibrary {
    KeywordSpotterLibrary(
        createSpotter: { _, keywords in
            if keywords == file { throw KeywordCascadeError(message: keywords) }
            calls.events.append("create:\(keywords)")
            return OpaquePointer(bitPattern: 1)!
        },
        destroySpotter: { _ in calls.events.append("destroySpotter") },
        createStream: { _ in OpaquePointer(bitPattern: 2) },
        destroyStream: { _ in calls.events.append("destroyStream") },
        accept: { _, _, _ in true },
        readiness: { _, _ in 0 },
        decode: { _, _ in true },
        resultJSON: { _, _ in nil })
}

final class NativeBindingPortTests: XCTestCase {
    private let messages = SpeechNativeTextCore.Messages(
        conditioningRejected: "c", detokenizationRejected: { "d\($0)" }, invalidUTF8: "u")

    private func makeSpotting(_ library: KeywordSpotterLibrary) throws -> LibraryKeywordSpotting {
        try LibraryKeywordSpotting(
            library: library, modelDirectory: "m", wakeKeywordsFile: "wake", confirmKeywordsFile: "confirm",
            configuration: KeywordCascadeConfiguration(wakeKeyword: "W", commandKeywords: ["STOP"]))
    }

    func testSpotterHandlesAreReleased() throws {
        let calls = Calls()
        var spotting: LibraryKeywordSpotting? = try makeSpotting(fakeLibrary(calls))
        XCTAssertNil(spotting?.consume([0, 0]))
        spotting = nil
        XCTAssertEqual(calls.events.filter { $0 == "destroyStream" }.count, 1)
        XCTAssertEqual(calls.events.filter { $0 == "destroySpotter" }.count, 2)
    }

    func testAFailedConfirmSpotterReleasesTheWakeSpotter() {
        let calls = Calls()
        XCTAssertThrowsError(try makeSpotting(fakeLibrary(calls, failing: "confirm")))
        XCTAssertEqual(calls.events, ["create:wake", "destroySpotter"])
    }

    func testRawPolicyAndEmptyAudioSkipConditioning() throws {
        let core = SpeechNativeTextCore(condition: { _, _ in false }, detokenize: { _ in (0, Data()) },
                                        messages: messages)
        XCTAssertEqual(try core.condition([1], sampleRate: 16_000, policy: "RAW"), [1])
        XCTAssertEqual(try core.condition([], sampleRate: 16_000, policy: "hpf"), [])
        XCTAssertThrowsError(try core.condition([1], sampleRate: 16_000, policy: "hpf")) {
            XCTAssertEqual(($0 as? SpeechNativeTextError)?.kind, .conditioningRejected)
        }
        XCTAssertEqual(try core.detokenize(["a"]), "")
    }

    func testDetokenizationFailures() {
        let rejected = SpeechNativeTextCore(condition: { _, _ in true }, detokenize: { _ in (3, nil) },
                                            messages: messages)
        XCTAssertThrowsError(try rejected.detokenize(["a"])) {
            XCTAssertEqual($0.localizedDescription, "d3")
        }
        let invalid = SpeechNativeTextCore(condition: { _, _ in true }, detokenize: { _ in (0, Data([0xFF])) },
                                           messages: messages)
        XCTAssertThrowsError(try invalid.detokenize(["a"])) {
            XCTAssertEqual(($0 as? SpeechNativeTextError)?.kind, .invalidUTF8)
        }
    }

    func testEnvironmentOverridesAreClampedAndChecked() {
        let keys = ParakeetEnvironmentKeys(beamWidth: "B", emitReward: "E", disablePredictorCache: "D")
        var options = ParakeetOptions()
        let reward = options.emitReward
        options.apply(environment: ["B": " 99 ", "E": "-1", "D": ""], keys: keys)
        XCTAssertEqual(options.beamWidth, 8)
        XCTAssertEqual(options.emitReward, reward)
        XCTAssertFalse(options.predictorCacheEnabled)
        options.apply(environment: ["E": "0.5"], keys: keys)
        XCTAssertEqual(options.emitReward, 0.5)
        XCTAssertTrue(options.predictorCacheEnabled)
    }

    func testOnlyPaidModelsNeedAnEntitlement() async throws {
        let free = try await ModelDownloadAuthorization.grantOrEntitledBearer(
            backend: "free-v1", freeBackendPrefix: "free", entitlement: { (nil, false) }, otherwise: Paid())
        XCTAssertEqual(free, .workerGrant)
        let paid = try await ModelDownloadAuthorization.grantOrEntitledBearer(
            backend: "paid", freeBackendPrefix: "free", entitlement: { ("t", true) }, otherwise: Paid())
        XCTAssertEqual(paid, .bearer("t"))
        do {
            _ = try await ModelDownloadAuthorization.grantOrEntitledBearer(
                backend: "paid", freeBackendPrefix: "free", entitlement: { ("t", false) }, otherwise: Paid())
            XCTFail("an unentitled paid download must fail")
        } catch is Paid {}
    }
}
