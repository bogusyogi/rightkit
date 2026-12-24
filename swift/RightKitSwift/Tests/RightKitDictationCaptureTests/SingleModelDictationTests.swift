import Foundation
import RightKitSpeech
import Testing
@testable import RightKitDictationCapture

private struct OneModel: ModelSetupModel {
    let modelID = "one"
    let displayName = "One"
    let spec = ModelArtifactSpec(
        id: "one", backend: "one", platform: "macos", route: "/models/one.tar.gz", directoryName: "one",
        expectedSHA256: String(repeating: "a", count: 64))
    let retiredSpecs: [ModelArtifactSpec] = []

    static func == (lhs: OneModel, rhs: OneModel) -> Bool { lhs.modelID == rhs.modelID }
    func hash(into hasher: inout Hasher) { hasher.combine(modelID) }
}

@Test func aFailedDictationOffersTheOneThingThatCanFixIt() {
    typealias Recovery = ComposerDictationRecovery
    #expect(Recovery(hasError: false, needsMicrophoneSettings: true, needsModelDownload: true) == nil)
    #expect(Recovery(hasError: true, needsMicrophoneSettings: true, needsModelDownload: true) == .openSettings)
    #expect(Recovery(hasError: true, needsMicrophoneSettings: false, needsModelDownload: true) == .downloadModel)
    #expect(Recovery(hasError: true, needsMicrophoneSettings: false, needsModelDownload: false) == .retry)
}

@Test func aOneModelCatalogueAlwaysSelectsItAndDownloadsItsRouteFromTheWorker() {
    let settings = SingleModelDictationSettings(
        storageFolderName: "f", userAgent: "u", sessionIdentifier: "s", stagingAppGroup: nil,
        deviceIDPrefix: "p-", deviceIDKey: "k", workerBase: "https://models.example.invalid",
        allowCellularDefaultsKey: "c", pendingPreparationDefaultsKey: "pending",
        pendingPreparationStartedAtDefaultsKey: "started")
    let model = OneModel()
    let configuration = settings.configuration(for: model, vendorIdentifier: nil, invalidate: { _ in })
    #expect(configuration.availableModels == [model])
    #expect(configuration.isKnownModelID("one"))
    #expect(!configuration.isKnownModelID("two"))
    #expect(configuration.loadSelectedModel(.standard) == model)
    let download = configuration.downloadConfig(model)
    #expect(download.signedURL?.absoluteString == "https://models.example.invalid/models/one.tar.gz")
    #expect(download.expectedSHA256 == model.spec.expectedSHA256)
    #expect(download.workerBase == "https://models.example.invalid")
}
