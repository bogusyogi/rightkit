import Foundation
#if canImport(UIKit) && !os(watchOS)
import UIKit
#endif

/// The device and install facts attached to a feedback report. No addresses, tokens or account ids.
public struct FeedbackDiagnosticsBlock: Equatable, Sendable {
    public let installId: String
    public let appVersion: String
    public let osVersion: String
    public let deviceModel: String
    public let connectionCheckSummary: [String]

    public init(
        installId: String,
        appVersion: String,
        osVersion: String,
        deviceModel: String,
        connectionCheckSummary: [String]
    ) {
        self.installId = installId
        self.appVersion = appVersion
        self.osVersion = osVersion
        self.deviceModel = deviceModel
        self.connectionCheckSummary = connectionCheckSummary
    }

    #if canImport(UIKit) && !os(watchOS)
    @MainActor public static func capture(
        installId: String,
        appVersion: String,
        connectionCheckSummary: [String]
    ) -> FeedbackDiagnosticsBlock {
        FeedbackDiagnosticsBlock(
            installId: installId,
            appVersion: appVersion,
            osVersion: UIDevice.current.systemVersion,
            deviceModel: UIDevice.current.model,
            connectionCheckSummary: connectionCheckSummary
        )
    }
    #endif

    public var renderedText: String {
        """
        Install ID: \(installId)
        App version: \(appVersion)
        OS version: \(osVersion)
        Device model: \(deviceModel)
        Connection checks: \(connectionCheckSummary.joined(separator: ", "))
        """
    }
}
