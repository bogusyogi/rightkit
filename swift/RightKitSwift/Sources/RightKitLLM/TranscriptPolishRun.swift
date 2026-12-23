import Foundation

/// One AI polish pass over a transcript: the gate order of ``AIPolishFlow``, then the record of what
/// happened and the note the host appends to its status line.
public enum TranscriptPolishRun {
    public struct Labels: Sendable {
        public var localSuffix: String
        public var onDeviceSuffix: String
        public var cloudSuffix: String
        public var onDeviceOutcome: String
        public var cloudOutcome: @Sendable (_ providerName: String) -> String
        public var consentMissingOutcome: @Sendable (_ providerName: String) -> String
        public var failedOutcome: @Sendable (_ reason: String) -> String

        public init(
            localSuffix: String, onDeviceSuffix: String, cloudSuffix: String, onDeviceOutcome: String,
            cloudOutcome: @escaping @Sendable (_ providerName: String) -> String,
            consentMissingOutcome: @escaping @Sendable (_ providerName: String) -> String,
            failedOutcome: @escaping @Sendable (_ reason: String) -> String
        ) {
            self.localSuffix = localSuffix
            self.onDeviceSuffix = onDeviceSuffix
            self.cloudSuffix = cloudSuffix
            self.onDeviceOutcome = onDeviceOutcome
            self.cloudOutcome = cloudOutcome
            self.consentMissingOutcome = consentMissingOutcome
            self.failedOutcome = failedOutcome
        }
    }

    /// The chosen route, the ID traced for it, and the name shown for it (the ID when nil).
    public struct Selection {
        public var route: AIPolishRoute
        public var providerID: String
        public var providerName: String?

        public init(route: AIPolishRoute, providerID: String = "", providerName: String? = nil) {
            self.route = route
            self.providerID = providerID
            self.providerName = providerName
        }
    }

    @MainActor
    public static func run(
        enabled: Bool,
        isEntitled: @MainActor () async -> Bool,
        select: @MainActor () -> Selection,
        local: @MainActor () -> String,
        labels: Labels,
        saveOutcome: @MainActor (String) -> Void,
        trace: @MainActor (String, [String: Any]) -> Void
    ) async -> (text: String, suffix: String) {
        var providerID = ""
        var providerName: String?
        let result = await AIPolishFlow.run(
            enabled: enabled,
            isEntitled: isEntitled,
            route: {
                let selection = select()
                providerID = selection.providerID
                providerName = selection.providerName
                return selection.route
            },
            local: local
        )
        let name = providerName ?? providerID

        switch result {
        case let .disabled(text):
            return (text, "")
        case let .local(text):
            return (text, labels.localSuffix)
        case let .consentMissing(text):
            saveOutcome(labels.consentMissingOutcome(name))
            trace("polish_cloud_consent_missing", ["provider": providerID])
            return (text, labels.localSuffix)
        case let .failed(text, error):
            saveOutcome(labels.failedOutcome(error.localizedDescription))
            trace("polish_ai_failed", ["provider": providerID, "error": error.localizedDescription])
            return (text, labels.localSuffix)
        case let .onDevice(text):
            saveOutcome(labels.onDeviceOutcome)
            return (text, labels.onDeviceSuffix)
        case let .cloud(text):
            saveOutcome(labels.cloudOutcome(name))
            return (text, labels.cloudSuffix)
        }
    }
}
