// Model setup and engines for a host that offers one on-device dictation model.
#if !os(watchOS)
import Foundation
import RightKitSpeech
#if os(iOS)
import UIKit
#endif

/// The host's names for one model's download, storage and settings.
public struct SingleModelDictationSettings: Sendable {
    public var storageFolderName: String
    public var userAgent: String
    public var sessionIdentifier: String
    public var stagingAppGroup: String?
    public var deviceIDPrefix: String
    public var deviceIDKey: String
    /// Base address of the Worker that grants model downloads.
    public var workerBase: String?
    public var allowCellularDefaultsKey: String
    public var pendingPreparationDefaultsKey: String
    public var pendingPreparationStartedAtDefaultsKey: String

    public init(
        storageFolderName: String,
        userAgent: String,
        sessionIdentifier: String,
        stagingAppGroup: String?,
        deviceIDPrefix: String,
        deviceIDKey: String,
        workerBase: String?,
        allowCellularDefaultsKey: String,
        pendingPreparationDefaultsKey: String,
        pendingPreparationStartedAtDefaultsKey: String
    ) {
        self.storageFolderName = storageFolderName
        self.userAgent = userAgent
        self.sessionIdentifier = sessionIdentifier
        self.stagingAppGroup = stagingAppGroup
        self.deviceIDPrefix = deviceIDPrefix
        self.deviceIDKey = deviceIDKey
        self.workerBase = workerBase
        self.allowCellularDefaultsKey = allowCellularDefaultsKey
        self.pendingPreparationDefaultsKey = pendingPreparationDefaultsKey
        self.pendingPreparationStartedAtDefaultsKey = pendingPreparationStartedAtDefaultsKey
    }
}

extension SingleModelDictationSettings {
    /// A catalogue of exactly `model`: it is always the selection, its route and digest name the download, and
    /// `invalidate` runs before its files change.
    func configuration<Model: ModelSetupModel>(
        for model: Model,
        vendorIdentifier: UUID?,
        invalidate: @escaping @Sendable (URL) async -> Void
    ) -> ModelSetupConfiguration<Model> {
        let prefix = deviceIDPrefix
        let key = deviceIDKey
        let base = workerBase
        return ModelSetupConfiguration<Model>(
            availableModels: [model],
            storageFolderName: storageFolderName,
            userAgent: userAgent,
            sessionIdentifier: sessionIdentifier,
            stagingAppGroup: stagingAppGroup,
            deviceID: {
                ModelGrantClient.stableDeviceID(prefix: prefix, vendorIdentifier: vendorIdentifier, key: key)
            },
            isKnownModelID: { $0 == model.modelID },
            loadSelectedModel: { _ in model },
            saveSelectedModel: { _, _ in },
            downloadConfig: { _ in
                ModelDownloadConfig.fromValues(
                    urlString: nil,
                    shaString: model.spec.expectedSHA256,
                    workerBaseString: base,
                    route: model.spec.route
                )
            },
            allowCellularDefaultsKey: allowCellularDefaultsKey,
            pendingPreparationDefaultsKey: pendingPreparationDefaultsKey,
            pendingPreparationStartedAtDefaultsKey: pendingPreparationStartedAtDefaultsKey,
            invalidate: invalidate
        )
    }
}

#if os(iOS)
@MainActor
public final class SingleModelDictationStore<Model: ModelSetupModel> {
    public let setup: ModelSetupController<Model>
    private let engineCache: SpeechEngineCache

    public init(model: Model, settings: SingleModelDictationSettings) {
        let cache = SpeechEngineCache()
        engineCache = cache
        setup = ModelSetupController(configuration: settings.configuration(
            for: model,
            vendorIdentifier: UIDevice.current.identifierForVendor,
            invalidate: { _ in cache.removeAll() }
        ))
    }

    /// Engines are cached until the model's files change.
    public func selector(for directory: URL) -> SpeechEngineSelector {
        var selector = SpeechEngineSelector(parakeetModelDirectory: directory)
        selector.engineCache = engineCache
        return selector
    }
}
#endif
#endif
