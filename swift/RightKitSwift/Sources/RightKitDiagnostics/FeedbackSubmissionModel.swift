import Foundation
import Observation

/// The mail draft a host offers when a report cannot be posted.
public enum FeedbackMail {
    public static func body(message: String, diagnostics: String) -> String {
        "\(message)\n\n---\n\(diagnostics)"
    }

    public static func url(to address: String, subject: String, body: String) -> URL? {
        var components = URLComponents()
        components.scheme = "mailto"
        components.path = address
        components.queryItems = [
            URLQueryItem(name: "subject", value: subject),
            URLQueryItem(name: "body", value: body)
        ]
        return components.url
    }
}

/// Sends one feedback report and publishes what happened. The host supplies the wording.
@MainActor
@Observable
public final class FeedbackSubmissionModel {
    public struct Messages: Sendable {
        public let rateLimited: String
        public let unreachable: String

        public init(rateLimited: String, unreachable: String) {
            self.rateLimited = rateLimited
            self.unreachable = unreachable
        }
    }

    public private(set) var isSending = false
    public private(set) var sentReference: String?
    public private(set) var statusMessage: String?

    private let messages: Messages

    public init(messages: Messages) {
        self.messages = messages
    }

    /// `onSent` runs after the reference has been on screen for 1.5 seconds.
    public func submit(
        _ send: @MainActor () async throws -> FeedbackSubmissionOutcome,
        onSent: @MainActor () -> Void
    ) async {
        isSending = true
        statusMessage = nil
        defer { isSending = false }
        do {
            switch try await send() {
            case .sent(let id):
                sentReference = id
                try? await Task.sleep(nanoseconds: 1_500_000_000)
                onSent()
            case .rateLimited:
                statusMessage = messages.rateLimited
            case .unavailable:
                statusMessage = messages.unreachable
            }
        } catch {
            statusMessage = messages.unreachable
        }
    }
}
