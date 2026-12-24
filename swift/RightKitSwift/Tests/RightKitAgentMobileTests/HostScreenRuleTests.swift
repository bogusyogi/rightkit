#if os(iOS) || os(macOS)
import Foundation
import Testing
@testable import RightKitAgentMobile

private func git(answering json: String) -> LocalGitService {
    LocalGitService(
        engine: LocalGitEngine(execute: { _ in strdup(json) }, release: { free($0) }), runtimeDirectory: ".agent/")
}

@MainActor @Test func aCloneNeedsARemoteAndASignIn() {
    let model = LocalGitCloneModel(git: git(answering: ""))
    #expect(model.canClone(remoteURL: " https://github.com/a/b.git ", isConnected: true))
    #expect(!model.canClone(remoteURL: " \n", isConnected: true))
    #expect(!model.canClone(remoteURL: "https://github.com/a/b.git", isConnected: false))
}

@MainActor @Test func aBranchNeedsANameAndAFetchOrTagPushASignIn() {
    let root = URL(fileURLWithPath: "/")
    let branches = LocalGitBranchModel(root: root, git: git(answering: ""))
    #expect(branches.canCreateBranch(" topic "))
    #expect(!branches.canCreateBranch("  "))
    #expect(branches.canFetch(isConnected: true))
    #expect(!branches.canFetch(isConnected: false))
    let history = LocalGitHistoryModel(root: root, git: git(answering: ""))
    #expect(history.canPushTag(isConnected: true))
    #expect(!history.canPushTag(isConnected: false))
}

@Test func aDiscardPreviewShowsOnlyTheStartAndNothingForNoText() {
    typealias Preview = LocalGitSourceModel.DiscardPreview
    #expect(Preview(path: "a", text: "").excerpt == nil)
    #expect(Preview(path: "a", text: "+x").excerpt == "+x")
    #expect(Preview(path: "a", text: String(repeating: "x", count: 601)).excerpt?.count == 600)
}

@Test func theBriefingRecapWinsAndABlankOneIsNotShown() throws {
    func briefing(_ recap: String) throws -> LocalSessionBriefing {
        let json = #"{"recap":"\#(recap)","suggestedFollowUp":"","knowledgeBriefing":""}"#
        return try JSONDecoder().decode(LocalSessionBriefing.self, from: Data(json.utf8))
    }
    #expect(LocalSessionBriefing.shownRecap(nil, fallback: " Plain. ") == "Plain.")
    #expect(LocalSessionBriefing.shownRecap(try briefing("Brief."), fallback: "Plain.") == "Brief.")
    #expect(LocalSessionBriefing.shownRecap(try briefing("  "), fallback: "Plain.") == nil)
    #expect(LocalSessionBriefing.shownRecap(nil, fallback: nil) == nil)
}
#endif
