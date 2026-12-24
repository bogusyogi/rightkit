import XCTest
import RightKitAIUsage

final class ProviderConnectionsTests: XCTestCase {
    private let rules = RightKitProviderConnections.Rules(
        isModelCell: { $0.contains(":model:") }, isOnByDefault: { $0.hasPrefix("a") }, firstList: ["a", "b"])

    func testDefaultsDecideUntilTheFirstSwitch() {
        var gauges = RightKitProviderConnections(storedConnected: nil, storedSeen: [], disabledModels: [], rules: rules)
        XCTAssertTrue(gauges.isConnected("a-work", rules))
        XCTAssertFalse(gauges.isConnected("c", rules))
        gauges.set(false, for: "a", rules)
        XCTAssertEqual(gauges.connected, ["b"])
        XCTAssertFalse(gauges.isConnected("a-work", rules))
    }

    func testOnlyANovelDefaultGaugeIsConnected() {
        var gauges = RightKitProviderConnections(
            storedConnected: ["b", "b:model:x"], storedSeen: [], disabledModels: [], rules: rules)
        XCTAssertEqual(gauges.seen, ["b"])
        gauges.reconcile(discovered: ["a", "b", "c", "a:model:y"], rules)
        XCTAssertEqual(gauges.connected, ["a", "b"])
        XCTAssertEqual(gauges.seen, ["a", "b", "c"])
        gauges.set(false, for: "a", rules)
        gauges.reconcile(discovered: ["a"], rules)
        XCTAssertFalse(gauges.isConnected("a", rules))
    }

    func testAModelCellIsSwitchedApart() {
        var gauges = RightKitProviderConnections(storedConnected: nil, storedSeen: [], disabledModels: [], rules: rules)
        gauges.set(false, for: "a:model:y", rules)
        XCTAssertFalse(gauges.isStored)
        XCTAssertFalse(gauges.isConnected("a:model:y", rules))
    }

    func testAModelCellIsKnownByItsMarkUnlessTheHostSaysOtherwise() {
        XCTAssertTrue(RightKitProviderConnections.isModelCell("a:model:y"))
        XCTAssertFalse(RightKitProviderConnections.isModelCell("a-model"))
        let plain = RightKitProviderConnections.Rules(isOnByDefault: { _ in false }, firstList: [])
        var gauges = RightKitProviderConnections(storedConnected: nil, storedSeen: [], disabledModels: [], rules: plain)
        XCTAssertTrue(gauges.isConnected("a:model:y", plain))
        gauges.set(false, for: "a:model:y", plain)
        XCTAssertEqual(gauges.disabledModels, ["a:model:y"])
    }

    func testAProfileIsMutedWithItsProvider() {
        XCTAssertTrue(RightKitProviderConnections.isMuted("a-work", in: ["a"], families: ["a"]))
        XCTAssertFalse(RightKitProviderConnections.isMuted("a", in: ["a-work"], families: ["a"]))
    }

    func testTheWarningStaysBelowTheCriticalLimit() {
        XCTAssertEqual(RightKitUsageLimits.warning(0.95, below: 0.9), 0.89, accuracy: 1e-9)
        XCTAssertEqual(RightKitUsageLimits.critical(0.5, above: 0.7), 0.71, accuracy: 1e-9)
    }
}
