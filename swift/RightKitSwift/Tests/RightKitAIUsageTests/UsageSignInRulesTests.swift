import Foundation
import RightKitAgentSessions
import XCTest

@testable import RightKitAIUsage

final class UsageSignInRulesTests: XCTestCase {
    private func instruction(_ route: UsageSignInRoute, installed: Bool = true) -> UsageSignInInstruction {
        route.instruction(mustRun: ["Watched"], isInstalled: { _ in installed })
    }

    func testInstructions() {
        XCTAssertEqual(instruction(.modal(name: "A")), .signIn(name: "A"))
        XCTAssertEqual(instruction(.openApp(bundleID: "b", name: "Watched")), .keepAppRunning(name: "Watched"))
        XCTAssertEqual(instruction(.openApp(bundleID: "b", name: "A")), .signInWithApp(name: "A"))
        XCTAssertEqual(instruction(.guidance("g")), .guidance("g"))
        XCTAssertEqual(instruction(.command("tool login", name: "A"), installed: false), .installTool(name: "A"))
        XCTAssertEqual(instruction(.command("tool login", name: "A")), .browserCommand("tool login"))
        XCTAssertEqual(instruction(.command("tool", name: "A")), .terminalCommand("tool"))
    }

    func testUnnamedRowsAreNamedFromTheirKind() {
        func row(_ kind: String) -> String { ClaudeUsageWording.unnamedRow(kind, weekly: { "\($0) / week" }) }
        XCTAssertEqual(row("weekly_new_model"), "New Model / week")
        XCTAssertEqual(row("daily_total"), "Daily Total")
    }

    #if os(macOS)
    func testOnlyTheDefaultCodexProfileSignsInThroughTheApp() {
        let home = URL(fileURLWithPath: "/home")
        XCTAssertEqual(
            RightKitCodexProfile.default(home: home).signInRoute(name: "n"),
            .openApp(bundleID: "com.openai.codex", name: "Codex"))
        let other = RightKitCodexProfile(slug: "work", configDirectory: home.appendingPathComponent(".codex-work"))
        guard case .command(let command, let name, _) = other.signInRoute(name: "n") else {
            return XCTFail("another profile signs in by command")
        }
        XCTAssertEqual(command, other.signInCommand)
        XCTAssertEqual(name, "n")
    }
    #endif
}
