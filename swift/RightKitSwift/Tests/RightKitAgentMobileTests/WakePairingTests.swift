import RightKitAgentClient
import Testing
@testable import RightKitAgentMobile

private struct Unreadable: DaemonPersisting {
    struct Failure: Error {}
    func loadDaemons() throws -> [DaemonConfig] { throw Failure() }
    func saveDaemons(_ daemons: [DaemonConfig]) throws {}
    func loadActiveBase() throws -> String? { throw Failure() }
    func saveActiveBase(_ base: String?) throws {}
}

@Test func pairingsThatCannotBeReadNameNoComputer() {
    #expect(Unreadable().wakeComputers().isEmpty)
    #expect(Unreadable().wakeActiveBase() == nil)
}
