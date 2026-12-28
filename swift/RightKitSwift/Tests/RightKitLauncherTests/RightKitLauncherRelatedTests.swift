import Foundation
import XCTest
@testable import RightKitLauncher

final class RightKitLauncherRelatedTests: XCTestCase {
    func testAQueryCarriesThePreparedTextsAndNothingPrivate() throws {
        let texts = RightKitLauncherRelatedTexts(
            notes: [(id: "n", text: "a \"note\"")], snippets: [(name: "sig", body: "regards")],
            clips: [
                .init(key: "clip:open", body: "copied", isPrivate: false),
                .init(key: "clip:hidden", body: "hunter2", isPrivate: true),
            ])
        for query in ["tax", "letter"] {
            let sent = try XCTUnwrap(texts.params(query: query, names: ["Safari"]))
            XCTAssertFalse(String(decoding: sent, as: UTF8.self).contains("hunter2"))
            let object = try XCTUnwrap(try JSONSerialization.jsonObject(with: sent) as? [String: Any])
            XCTAssertEqual(object["query"] as? String, query)
            XCTAssertEqual(object["names"] as? [String], ["Safari"])
            let rows = try XCTUnwrap(object["texts"] as? [[String: String]])
            XCTAssertEqual(rows.map { $0["key"] }, ["note:n", "snippet:0", "clip:open"])
            XCTAssertEqual(rows.map { $0["body"] }, ["a \"note\"", "sig\nregards", "copied"])
        }
    }

    func testItSearchesByMeaningOnlyWhenNoNameAnswersOrTheQueryIsLong() {
        XCTAssertFalse(RightKitLauncherRelatedTexts.eligible(query: "chrome", names: ["Google Chrome"]))
        XCTAssertTrue(RightKitLauncherRelatedTexts.eligible(query: "tax letter", names: ["Letterboxd"]))
        XCTAssertTrue(RightKitLauncherRelatedTexts.eligible(query: "tax return letter", names: ["Tax return letter"]))
        XCTAssertFalse(RightKitLauncherRelatedTexts.eligible(query: "  ", names: []))
    }
}
