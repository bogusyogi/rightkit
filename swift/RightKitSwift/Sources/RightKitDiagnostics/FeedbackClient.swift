import Foundation

public enum FeedbackSubmissionOutcome: Equatable, Sendable {
    case sent(reportId: String)
    case rateLimited(retryAfterSeconds: Int?)
    case unavailable
}

/// The server refused the report. The host supplies the wording.
public enum FeedbackRejection: Error, Equatable, Sendable {
    case tooLarge
    case invalid
}

/// Posts one feedback report (schema 1) to the host's endpoint.
public struct FeedbackClient: Sendable {
    public typealias Send = @Sendable (URLRequest) async throws -> (Data, URLResponse)

    private let endpoint: URL
    private let platform: String

    public init(endpoint: URL, platform: String) {
        self.endpoint = endpoint
        self.platform = platform
    }

    private struct Accepted: Decodable {
        let report_id: String
    }

    public func submit(
        installID: String,
        appVersion: String,
        channel: String,
        message: String,
        diagnostics: String,
        send: Send
    ) async throws -> FeedbackSubmissionOutcome {
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withInternetDateTime]
        formatter.timeZone = .current
        let body: [String: Any] = [
            "schema_version": 1,
            "install_id": installID,
            "occurred_at": formatter.string(from: Date()),
            "app_version": appVersion,
            "platform": platform,
            "channel": channel,
            "message": String(message.prefix(4000)),
            "diagnostics": diagnostics,
            "contact": NSNull()
        ]
        var request = URLRequest(url: endpoint)
        request.httpMethod = "POST"
        request.timeoutInterval = 15
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        request.httpBody = try JSONSerialization.data(withJSONObject: body)

        let data: Data
        let response: URLResponse
        do {
            (data, response) = try await send(request)
        } catch {
            return .unavailable
        }
        guard let http = response as? HTTPURLResponse else { return .unavailable }
        switch http.statusCode {
        case 202:
            guard let accepted = try? JSONDecoder().decode(Accepted.self, from: data) else { return .unavailable }
            return .sent(reportId: accepted.report_id)
        case 429:
            return .rateLimited(retryAfterSeconds: http.value(forHTTPHeaderField: "Retry-After").flatMap { Int($0) })
        case 400:
            throw FeedbackRejection.invalid
        case 413:
            throw FeedbackRejection.tooLarge
        default:
            return .unavailable
        }
    }
}
