import Foundation

/// An error that carries its own user-facing reason for a failed capture start.
public protocol AudioCaptureFailureDescribing: Error {
    var captureFailureMessage: String? { get }
}

/// Which microphone start failures are worth another attempt, and which message each one gets.
public enum CaptureRecoveryRules {
    public static let failedInitializationCode = -1_080_000_240
    public static let routeSettlingCode = 2_003_329_396
    public static let sessionActivationContendedCode = 561_015_905
    public static let cannotInterruptOthersCode = 560_557_684

    public struct Messages: Sendable {
        public let sessionContended: String
        public let inputDidNotStart: String
        public let backgroundStartRefused: String
        public let other: String

        public init(sessionContended: String, inputDidNotStart: String, backgroundStartRefused: String, other: String) {
            self.sessionContended = sessionContended
            self.inputDidNotStart = inputDidNotStart
            self.backgroundStartRefused = backgroundStartRefused
            self.other = other
        }
    }

    public static func isRetryable(_ error: NSError) -> Bool {
        if error.code == failedInitializationCode
            || error.code == routeSettlingCode
            || error.code == sessionActivationContendedCode
            || error.code == cannotInterruptOthersCode {
            return true
        }
        let description = error.description.lowercased()
        return description.contains("format") || description.contains("input")
    }

    public static func failureReason(_ error: Error, messages: Messages) -> String {
        if let message = (error as? AudioCaptureFailureDescribing)?.captureFailureMessage {
            return message
        }
        switch (error as NSError).code {
        case sessionActivationContendedCode:
            return messages.sessionContended
        case failedInitializationCode, routeSettlingCode:
            return messages.inputDidNotStart
        case cannotInterruptOthersCode:
            return messages.backgroundStartRefused
        default:
            return messages.other
        }
    }
}
