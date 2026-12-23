import Foundation
import RightKitCloudSync

/// The host's names and wording for sync. Record types, field keys, tags and record-name prefixes are
/// the wire schema and are not configurable.
public struct IngestSyncConfiguration: Sendable {
    public var containerIdentifier: String
    public var zoneName: String
    public var subscriptionID: String
    public var enabledDefaultsKey: String
    public var deviceIDDefaultsKey: String
    public var stateFileName: String
    public var ledgerFileName: String
    /// Name announced to the Mac; nil uses the device's own name.
    public var deviceName: String?
    public var messages: SyncMessages

    public init(
        containerIdentifier: String,
        zoneName: String,
        subscriptionID: String,
        enabledDefaultsKey: String,
        deviceIDDefaultsKey: String,
        stateFileName: String,
        ledgerFileName: String,
        deviceName: String? = nil,
        messages: SyncMessages
    ) {
        self.containerIdentifier = containerIdentifier
        self.zoneName = zoneName
        self.subscriptionID = subscriptionID
        self.enabledDefaultsKey = enabledDefaultsKey
        self.deviceIDDefaultsKey = deviceIDDefaultsKey
        self.stateFileName = stateFileName
        self.ledgerFileName = ledgerFileName
        self.deviceName = deviceName
        self.messages = messages
    }
}

/// The host's Keychain names. Kept apart from `IngestSyncConfiguration` because the credential switch
/// is independent of CloudKit sync.
public struct IngestCredentialConfiguration: Sendable {
    public var accessGroup: String
    public var service: String
    public var syncEnabledDefaultsKey: String
    public var syncConsentMarker: String
    /// The app's sentence for a Keychain status the system has no text for.
    public var keychainErrorMessage: @Sendable (OSStatus) -> String

    public init(
        accessGroup: String,
        service: String,
        syncEnabledDefaultsKey: String,
        syncConsentMarker: String,
        keychainErrorMessage: @escaping @Sendable (OSStatus) -> String
    ) {
        self.accessGroup = accessGroup
        self.service = service
        self.syncEnabledDefaultsKey = syncEnabledDefaultsKey
        self.syncConsentMarker = syncConsentMarker
        self.keychainErrorMessage = keychainErrorMessage
    }
}
