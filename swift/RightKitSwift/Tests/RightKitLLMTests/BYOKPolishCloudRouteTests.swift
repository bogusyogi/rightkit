import Foundation
import Testing
@testable import RightKitLLM

private struct Unreadable: Error, Equatable {}

@MainActor
private func store(_ read: @escaping (String) throws -> String?) -> BYOKPolishKeyStore {
    BYOKPolishKeyStore(
        providerIDs: ["one"], selectedProviderKey: "selected", lastOutcomeKey: "outcome",
        defaultProvider: "one", legacyService: "legacy",
        credentials: .init(
            read: read, write: { _, _ in }, removeEverywhere: { _ in },
            hasCompletedMigration: { true }, migrateLegacyItem: { _, _ in true }, markMigrationComplete: {}))
}

@MainActor
private func route(_ keys: BYOKPolishKeyStore) -> TranscriptPolishRun.Selection.Cloud? {
    TranscriptPolishRun.Selection.Cloud.keyed(
        providerID: "one", providerName: "One", keys: keys, unreadable: Unreadable(), send: { "sent \($0)" })
}

@MainActor
@Test func keyedCloudRouteNeedsAStoredKey() async throws {
    #expect(route(store { _ in nil }) == nil)
    #expect(route(store { _ in "" }) == nil)
    let cloud = try #require(route(store { _ in "k" }))
    #expect(cloud.providerID == "one")
    #expect(cloud.providerName == "One")
    #expect(try await cloud.send() == "sent k")
}

@MainActor
@Test func keyedCloudRouteReportsAnUnreadableKey() async throws {
    let cloud = try #require(route(store { _ in throw Unreadable() }))
    await #expect(throws: Unreadable.self) { _ = try await cloud.send() }
}
