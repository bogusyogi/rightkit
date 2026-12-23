import XCTest
@testable import RightKitAgentClient

private struct ListProvider: CommandPaletteProvider {
    let id: String
    let titles: [String]

    @MainActor func results(for query: String) -> [CommandPaletteResult] {
        titles.filter { query.isEmpty || $0.contains(query) }
            .map { CommandPaletteResult(id: $0, title: $0, providerID: id, kind: .action(id: $0)) }
    }
}

final class CommandPaletteStoreTests: XCTestCase {
    @MainActor
    func testRegisterKeepsOneProviderPerIdAndResultsFollowRegistrationOrder() {
        let store = CommandPaletteStore()
        store.register(ListProvider(id: "a", titles: ["alpha"]))
        store.register(ListProvider(id: "b", titles: ["beta"]))
        store.register(ListProvider(id: "a", titles: ["other"]))
        XCTAssertEqual(store.results.map(\.title), ["alpha", "beta"])
    }

    @MainActor
    func testQueryIsTrimmedBeforeProvidersSeeIt() {
        let store = CommandPaletteStore(providers: [ListProvider(id: "a", titles: ["alpha", "beta"])])
        store.query = "  bet \n"
        XCTAssertEqual(store.results.map(\.title), ["beta"])
    }
}
