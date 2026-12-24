#if os(macOS)
import XCTest

@testable import RightKitEngineClient

final class RightKitHubSupervisorTests: XCTestCase {
    func testASpawnedHubGetsTheFlagsThatApply() {
        let flags = RightKitHubSupervisor.Flags(
            background: "--bg", ownerPipe: "--pipe", engineExpected: "--engine", owned: "--owned", tied: "--tied")
        XCTAssertEqual(
            flags.spawn(["--bg"], ownerChannel: true, expectsEngine: true), ["--bg", "--pipe", "--engine", "--owned"])
        XCTAssertEqual(flags.spawn(["--section", "a"], ownerChannel: false, expectsEngine: false),
                       ["--section", "a", "--owned"])
    }
}
#endif
