import Foundation
import RightKitLicense

/// Links a phone number to the signed-in account: request a code, then confirm it.
/// The host supplies both endpoints, the session token and all wording.
public struct PhoneRecoveryClient: Sendable {
    public enum State: Equatable, Sendable {
        /// The number cannot be edited once a code has been sent to it.
        public var locksNumber: Bool { self != .unlinked }
        case unlinked
        case codeSent(phoneNumber: String)
        case verified(phoneNumber: String)
    }

    public enum Failure: Error, Equatable, Sendable {
        case notSignedIn
        case invalidPhone
        case invalidCode
        case codeExpired
        case sessionExpired
        case rateLimited(retryAfterSeconds: Int?)
        case unavailable
        case server(String)

        /// Whole minutes to wait after a rate limit, rounded up and at least one; nil when the server named no time.
        public var retryAfterMinutes: Int? {
            guard case .rateLimited(let seconds?) = self else { return nil }
            return max(1, seconds / 60 + (seconds % 60 > 0 ? 1 : 0))
        }
    }

    private let requestURL: URL
    private let confirmURL: URL
    private let transport: any ContinuityBridgeTransport
    private let sessionToken: @Sendable () -> String?

    public init(
        requestURL: URL,
        confirmURL: URL,
        transport: any ContinuityBridgeTransport = URLSession.shared,
        sessionToken: @escaping @Sendable () -> String?
    ) {
        self.requestURL = requestURL
        self.confirmURL = confirmURL
        self.transport = transport
        self.sessionToken = sessionToken
    }

    /// The account server's own endpoints under `baseURL`.
    public init(
        baseURL: URL,
        transport: any ContinuityBridgeTransport = URLSession.shared,
        sessionToken: @escaping @Sendable () -> String?
    ) {
        let phone = baseURL.appendingPathComponent("v1/shop/account/recovery/phone")
        self.init(
            requestURL: phone.appendingPathComponent("request"),
            confirmURL: phone.appendingPathComponent("confirm"),
            transport: transport,
            sessionToken: sessionToken
        )
    }

    public func requestVerificationCode(for phoneNumber: String) async throws -> State {
        let phone = Self.normalise(phoneNumber)
        guard phone.range(of: #"^\+[1-9][0-9]{7,14}$"#, options: .regularExpression) != nil else {
            throw Failure.invalidPhone
        }
        guard let token = sessionToken() else { throw Failure.notSignedIn }
        let outcome = try await post(requestURL, ["phone": phone], token: token)
        switch outcome.status {
        case 200..<300:
            return .codeSent(phoneNumber: phone)
        case 400 where outcome.error == "invalid_phone":
            throw Failure.invalidPhone
        default:
            throw Self.failure(outcome)
        }
    }

    public func confirmVerificationCode(_ code: String, for phoneNumber: String) async throws -> State {
        let phone = Self.normalise(phoneNumber)
        guard code.range(of: #"^[0-9]{6}$"#, options: .regularExpression) != nil else {
            throw Failure.invalidCode
        }
        guard phone.range(of: #"^\+[1-9][0-9]{7,14}$"#, options: .regularExpression) != nil else {
            throw Failure.invalidPhone
        }
        guard let token = sessionToken() else { throw Failure.notSignedIn }
        let outcome = try await post(confirmURL, ["phone": phone, "code": code], token: token)
        switch outcome.status {
        case 200..<300:
            guard outcome.verified else { throw Failure.server("") }
            return .verified(phoneNumber: phone)
        case 400 where outcome.error == "code_invalid":
            throw Failure.invalidCode
        case 400 where outcome.error == "code_expired":
            throw Failure.codeExpired
        case 400 where outcome.error == "invalid_phone":
            throw Failure.invalidPhone
        default:
            throw Self.failure(outcome)
        }
    }

    static func normalise(_ phoneNumber: String) -> String {
        let removed = Set(" -.()")
        return String(phoneNumber.filter { !removed.contains($0) })
    }

    private static func failure(_ outcome: PostOutcome) -> Failure {
        switch outcome.status {
        case 401: return .sessionExpired
        case 429: return .rateLimited(retryAfterSeconds: outcome.retryAfter)
        case 503: return .unavailable
        default: return .server(outcome.error)
        }
    }

    private struct PostOutcome {
        let status: Int
        let error: String
        let retryAfter: Int?
        let verified: Bool
    }

    private func post(_ url: URL, _ payload: [String: String], token: String) async throws -> PostOutcome {
        var request = URLRequest(url: url)
        request.httpMethod = "POST"
        request.timeoutInterval = 18
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.httpBody = try? JSONSerialization.data(withJSONObject: payload)
        request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        let data: Data
        let response: URLResponse
        do {
            (data, response) = try await transport.send(request)
        } catch {
            throw Failure.unavailable
        }
        guard let http = response as? HTTPURLResponse else { throw Failure.unavailable }
        let object = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any]
        return PostOutcome(
            status: http.statusCode,
            error: (object?["error"] as? String) ?? "",
            retryAfter: http.value(forHTTPHeaderField: "Retry-After").flatMap { Int($0) },
            verified: (object?["verified"] as? Bool) ?? false
        )
    }
}
