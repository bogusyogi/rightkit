#if os(iOS) || os(macOS)
import Foundation
import RightKitFS
import Testing
@testable import RightKitAgentMobile

private let trusted = LocalWorkspaceTrustStore.trusted
private let untrusted = LocalWorkspaceTrustStore.untrusted

@MainActor
private func emptyDecisions() throws -> LocalWorkspaceTrustStore {
    LocalWorkspaceTrustStore(defaults: try #require(UserDefaults(suiteName: "trust-\(UUID().uuidString)")))
}

/// The trust an engine opens with when `during` happens while the launch is still waiting.
@MainActor
private func openedTrust(
    _ decisions: LocalWorkspaceTrustStore, during: () -> Void, isCurrent: Bool = true
) async throws -> String? {
    var opened: String?
    try await AgentSessionTrust.open(
        "p", decisions: decisions, isCurrent: { isCurrent },
        prepare: { during() },
        engine: { _, trust in opened = trust })
    return opened
}

@MainActor
@Test func aRevokeClosesTheEngineAtOnceAndNothingOpensAsTrustedAgain() async throws {
    #expect(AgentSessionTrust.change(from: trusted, to: untrusted, turnActive: true) == .relaunch)
    #expect(AgentSessionTrust.change(from: trusted, to: untrusted, turnActive: false) == .relaunch)
    let decisions = try emptyDecisions()
    decisions.record(trusted, for: "p")
    let opened = try await openedTrust(decisions) { decisions.record(untrusted, for: "p") }
    #expect(opened == untrusted)
    #expect(try await openedTrust(decisions, during: {}, isCurrent: false) == nil)
}

@MainActor
@Test func aGrantDuringARunningTurnWaitsForTheNextTurn() {
    #expect(AgentSessionTrust.change(from: untrusted, to: trusted, turnActive: true) == .relaunchAfterTurn)
    #expect(AgentSessionTrust.change(from: untrusted, to: trusted, turnActive: false) == .relaunch)
    #expect(AgentSessionTrust.change(from: untrusted, to: untrusted, turnActive: true) == .keep)
}

@MainActor
@Test func anUndecidedProjectOpensUntrusted() async throws {
    let decisions = try emptyDecisions()
    #expect(AgentSessionTrust.current(for: "p", decisions) == untrusted)
    #expect(try await openedTrust(decisions, during: {}) == untrusted)
}

@Test func aStopIsRepeatedUntilTheTurnHasReturned() async {
    let turn = LocalTurnEnd()
    let stops = LocalTurnEnd()
    await turn.repeatUntilFinished {
        // The first stop is the one the engine loses as the turn starts.
        if stops.isFinished { turn.finish() }
        stops.finish()
    }
    #expect(turn.isFinished)
}
#endif
