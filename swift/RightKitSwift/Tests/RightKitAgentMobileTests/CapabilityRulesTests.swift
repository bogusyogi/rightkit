import Foundation
import RightKitAgentClient
import XCTest
@testable import RightKitAgentMobile

final class CapabilityRulesTests: XCTestCase {
    private func capability(_ id: String) -> MobileCapabilityStatus {
        MobileCapabilityStatus(id: id, name: id, available: true, reason: "", toolName: nil)
    }

    @MainActor
    func testEachCapabilityRunsItsOwnCheck() async {
        let model = MobileCapabilityStatusModel(messages: .init(
            checking: "checking", wasmNotConfigured: "none", wasmInvalid: "invalid", wasmPassed: "passed",
            wasmFailed: "failed"))
        func check(_ id: String, roots: [String] = [], configured: Bool = true) async -> String? {
            await model.check(
                capability(id), workspaceRoots: roots, fallbackRoot: "/root", wasmRuntimeConfigured: configured,
                probe: { "\($0) in \($1)" }, selfTest: { #"{"ok":true}"# })
            return model.probeResult
        }
        let editor = await check(MobileCapabilityStatus.codeEditorID)
        XCTAssertNil(editor)
        let unconfigured = await check(MobileCapabilityStatus.wasmComputeID, configured: false)
        XCTAssertEqual(unconfigured, "none")
        let wasm = await check(MobileCapabilityStatus.wasmComputeID)
        XCTAssertEqual(wasm, "passed")
        let first = await check("git", roots: ["/a", "/b"])
        XCTAssertEqual(first, "git in /a")
        let fallback = await check("git")
        XCTAssertEqual(fallback, "git in /root")
    }

    func testSkillsAreNotOfferedWithoutALiveCloudClient() {
        let cloud = DaemonConfig(base: "https://example.invalid", token: "t", targetKind: .cloud)
        XCTAssertNil(SkillInstallSource.offer(on: cloud, client: nil))
        XCTAssertNil(SkillInstallSource.offer(on: nil, client: nil))
    }

    func testMemoryDateIsReadAsWritten() {
        func item(_ createdAt: String) -> MemoryItem {
            MemoryItem(id: "1", scope: "s", content: "c", createdAt: createdAt, accessCount: 0, pinned: false)
        }
        XCTAssertEqual(item("1970-01-01T00:01:00Z").createdDate, Date(timeIntervalSince1970: 60))
        XCTAssertNil(item("yesterday").createdDate)
    }
}
