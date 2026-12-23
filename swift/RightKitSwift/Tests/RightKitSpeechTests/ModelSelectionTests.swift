import Foundation
import XCTest
@testable import RightKitSpeech

private struct Denied: Error {}

private enum Choice: String, ModelSetupModel {
    case first
    case second

    var modelID: String { rawValue }
    var displayName: String { rawValue }
    var spec: ModelArtifactSpec {
        ModelArtifactSpec(
            id: rawValue, backend: "b", platform: "p", route: "/r", directoryName: rawValue, expectedSHA256: "00")
    }
    var retiredSpecs: [ModelArtifactSpec] { [] }
}

final class ModelSelectionTests: XCTestCase {
    func testStoredChoiceFallsBackOnMissingOrUnknownValue() {
        let suite = NSTemporaryDirectory() + "rightkit.model-selection.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }

        XCTAssertEqual(Choice.stored(in: defaults, key: "model", fallback: .first), .first)
        Choice.second.store(in: defaults, key: "model")
        XCTAssertEqual(defaults.string(forKey: "model"), "second")
        XCTAssertEqual(Choice.stored(in: defaults, key: "model", fallback: .first), .second)
        defaults.set("gone", forKey: "model")
        XCTAssertEqual(Choice.stored(in: defaults, key: "model", fallback: .first), .first)
    }

    func testBearerNeedsEntitlementAndToken() throws {
        XCTAssertEqual(
            try ModelDownloadAuthorization.entitledBearer(token: " t ", isEntitled: true, otherwise: Denied()),
            .bearer(" t "))
        for (token, entitled) in [("t", false), ("  ", true), (nil, true)] as [(String?, Bool)] {
            XCTAssertThrowsError(try ModelDownloadAuthorization.entitledBearer(
                token: token, isEntitled: entitled, otherwise: Denied()))
        }
    }
}
