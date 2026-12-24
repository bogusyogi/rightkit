import Foundation
import RightKitEngineClient
import RightKitHub
import RightKitHubQA
import Testing

@Test func usageToneChangesAtItsThresholds() {
    #expect(HubTone.usage(0.59, warn: 0.6, bad: 0.85) == .ok)
    #expect(HubTone.usage(0.6, warn: 0.6, bad: 0.85) == .warn)
    #expect(HubTone.usage(0.85, warn: 0.6, bad: 0.85) == .bad)
    #expect(HubTone.usage(.nan, warn: 0.6, bad: 0.85) == .ok)
}

@Test func ownerChannelRefusalKeepsItsCode() {
    let error = HubFileBridge.ownerChannelRequired("no channel")
    #expect(error.code == "owner_channel_required")
    #expect(error.message == "no channel")
    #expect(!error.retryable)
}

@Test func absentResourceBundleIsNeverOpened() {
    let resources = HubResourceBundle(name: "Absent_Absent.bundle") {
        Issue.record("the module bundle was opened")
        return Bundle.main
    }
    #expect(resources.data("absent", "woff2") == nil)
}

@Test func recordedFileChoiceHonoursSingleSelection() async throws {
    let services = RecordingPlatformServices(chosenFiles: ["/a", "/b"])
    #expect(try await services.chooseFiles(multiple: true) == ["/a", "/b"])
    #expect(try await services.chooseFiles(multiple: false) == ["/a"])
}
