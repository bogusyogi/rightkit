import Testing
@testable import RightKitCloudSync

@MainActor @Test func syncToggleOrdersItsSteps() async {
    var steps: [String] = []
    func run(_ on: Bool) async -> Int? {
        await AppleSyncToggle.apply(
            on,
            setTranscripts: { _ in steps.append("transcripts") },
            setCredentials: { _ in steps.append("credentials"); return 2 },
            sync: { steps.append("sync") },
            resolveEntitlement: { steps.append("resolve") }
        )
    }
    #expect(await run(true) == 2)
    #expect(steps == ["transcripts", "credentials", "sync", "resolve"])
    steps = []
    #expect(await run(false) == nil)
    #expect(steps == ["transcripts", "credentials"])
}

@Test func syncStatusHasALogName() {
    #expect(TranscriptCloudSyncStatus.ready.name == "ready")
    #expect(TranscriptCloudSyncStatus.disabled.name == "disabled")
    #expect(TranscriptCloudSyncStatus.unavailable("No account").name == "unavailable")
}
