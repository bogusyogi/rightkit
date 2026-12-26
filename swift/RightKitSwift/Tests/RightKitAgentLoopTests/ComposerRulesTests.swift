import XCTest
@testable import RightKitAgentLoop

@MainActor
final class ComposerRulesTests: XCTestCase {
    private func offered(ready: Bool, canAsk: Bool, canAct: Bool, attached: Bool = false) -> [AgentComposer.Target] {
        AgentComposer.offeredTargets(ready: ready, canAsk: canAsk, canAct: canAct, attached: attached)
    }

    func testOnlyUsableTargetsAreOffered() {
        XCTAssertEqual(offered(ready: true, canAsk: true, canAct: true), [.auto, .agent, .computer, .act])
        XCTAssertEqual(offered(ready: false, canAsk: true, canAct: false), [.auto, .computer])
        XCTAssertEqual(offered(ready: false, canAsk: false, canAct: true), [.auto, .act])
        XCTAssertEqual(offered(ready: true, canAsk: true, canAct: false), [.auto, .agent, .computer])
    }

    func testNothingIsOfferedWithoutAComputerOrWithFiles() {
        XCTAssertEqual(offered(ready: true, canAsk: false, canAct: false), [])
        XCTAssertEqual(offered(ready: true, canAsk: true, canAct: true, attached: true), [])
    }

    func testRunOnIsOfferedOnlyForActingWithOtherComputers() {
        XCTAssertTrue(AgentComposer.offersRunOn(target: .act, hasActTargets: true))
        XCTAssertFalse(AgentComposer.offersRunOn(target: .act, hasActTargets: false))
        for target in [AgentComposer.Target.auto, .agent, .computer] {
            XCTAssertFalse(AgentComposer.offersRunOn(target: target, hasActTargets: true))
        }
    }

    func testAttachingWaitsForTheAgentAndThePhotos() {
        XCTAssertTrue(AgentComposer.canAttach(working: false, addingPhotos: false))
        XCTAssertFalse(AgentComposer.canAttach(working: true, addingPhotos: false))
        XCTAssertFalse(AgentComposer.canAttach(working: false, addingPhotos: true))
    }

    func testAnActivityWaitingForApprovalIsNotRunning() {
        XCTAssertTrue(AgentActivity.awaitingProvider.isRunning)
        XCTAssertTrue(AgentActivity.runningTool("read").isRunning)
        for activity in [AgentActivity.waitingForApproval, .finished, .failed, .stopped] {
            XCTAssertFalse(activity.isRunning)
        }
    }

    func testTheBuiltInFloorBlocksWithNoAppOrOwnerTerms() {
        let rules = AgentBlocklistRules(appTerms: [], storageKey: "test.blocked.\(UUID().uuidString)")
        for title in [
            "System Settings", "System Preferences", "Security review", "Reset Password", "Keychain Access",
            "Administrator", "sudo shell", "Authentication", "Touch ID", "Face ID",
        ] {
            XCTAssertTrue(rules.blocksChat(title: title), title)
        }
        XCTAssertFalse(rules.blocksChat(title: "Weekly notes"))
    }

    func testAppTermsAddToTheFloor() {
        let rules = AgentBlocklistRules(appTerms: ["vault door"], storageKey: "test.blocked.\(UUID().uuidString)")
        XCTAssertTrue(rules.blocksChat(title: "The Vault Door"))
        XCTAssertTrue(rules.blocksChat(title: "sudo"))
    }
}
