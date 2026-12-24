import XCTest
import RightKitGitHub

final class GitHubRepositoryIdentityTests: XCTestCase {
    func testOnlyASuffixDotGitIsRemoved() {
        let identity = GitHubRepositoryIdentity.parse(remoteURL: "https://github.com/ann/ann.github.io.git")
        XCTAssertEqual(identity?.owner, "ann")
        XCTAssertEqual(identity?.repository, "ann.github.io")
    }

    func testRemoteWithoutSuffixKeepsItsName() {
        let identity = GitHubRepositoryIdentity.parse(remoteURL: "https://github.com/ann/tools")
        XCTAssertEqual(identity?.repository, "tools")
    }
}
