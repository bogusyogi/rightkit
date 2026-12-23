#if os(macOS)
import Foundation

/// A delivery failure in words that name the app, ready for a system surface that shows
/// `errorDescription` (an App Intent, say).
public struct ActionDeliveryFailure: LocalizedError, Equatable, Sendable {
    public let detail: String
    public var errorDescription: String? { detail }

    public init(_ error: ActionDeliveryError, appName: String) {
        detail = error.describe(appName: appName)
    }
}

extension ActionDelivery {
    /// Like `submit(_:configuration:)`, throwing ``ActionDeliveryFailure`` for a delivery error.
    public static func submit(_ action: String, configuration: ActionDeliveryConfiguration, appName: String) async throws {
        do {
            try await submit(action, configuration: configuration)
        } catch let error as ActionDeliveryError {
            throw ActionDeliveryFailure(error, appName: appName)
        }
    }
}
#endif
