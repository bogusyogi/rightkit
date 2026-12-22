import Foundation
import Testing
@testable import RightKitAudio

@Test func microphoneTestFollowsTheSetupPage() {
    #expect(MicrophoneTestStepAction.onPageChange(isMicrophonePage: true, permissionGranted: true, isTesting: false) == .start)
    #expect(MicrophoneTestStepAction.onPageChange(isMicrophonePage: true, permissionGranted: false, isTesting: false) == .unchanged)
    #expect(MicrophoneTestStepAction.onPageChange(isMicrophonePage: false, permissionGranted: true, isTesting: true) == .stop)
}

@Test func savedAudioKeepsOnlyTheNewestCaptures() {
    let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: root) }
    let store = SavedAudioStore(root: root, maximumSavedCaptures: 1)
    #expect(store.save(samples: [], sessionID: "empty") == nil)
    store.save(samples: [0.1], sessionID: "a")
    store.save(samples: [0.1], sessionID: "b")
    #expect((try? FileManager.default.contentsOfDirectory(atPath: root.path))?.count == 1)
}
