import Foundation
import XCTest
@testable import RightKitGitHub

final class GitHubCheckRunTests: XCTestCase {
    func testAnUnfinishedRunShowsItsStatus() throws {
        func run(_ fields: String) throws -> GitHubCheckRun {
            try JSONDecoder().decode(GitHubCheckRun.self, from: Data(#"{"id":1,"name":"ci",\#(fields)}"#.utf8))
        }
        XCTAssertEqual(try run(#""status":"in_progress","conclusion":null"#).outcome, "in_progress")
        XCTAssertEqual(try run(#""status":"completed","conclusion":"failure""#).outcome, "failure")
    }
}
