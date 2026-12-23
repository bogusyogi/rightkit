import Foundation

/// Codex's `auth.json`. Errors carry no file content.
public enum CodexAuthFile {
    public struct Credential: Sendable {
        public let accessToken: String
        public let accountID: String
    }

    public struct Identity: Equatable, Sendable {
        public let email: String?
        public let plan: String?
    }

    public enum Failure: Error, Equatable {
        case missing
        case expired
    }

    public static func load(from url: URL, now: Date = Date()) throws -> Credential {
        struct Auth: Decodable {
            struct Tokens: Decodable {
                let access_token: String
                let account_id: String
            }
            let tokens: Tokens
        }
        guard let data = try? Data(contentsOf: url),
              let auth = try? JSONDecoder().decode(Auth.self, from: data),
              !auth.tokens.access_token.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              !auth.tokens.account_id.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        else { throw Failure.missing }

        if let expiry = claims(inJWT: auth.tokens.access_token)?["exp"] as? Double,
           expiry <= now.timeIntervalSince1970 {
            throw Failure.expired
        }
        return Credential(accessToken: auth.tokens.access_token, accountID: auth.tokens.account_id)
    }

    public static func identity(from url: URL) -> Identity? {
        guard let data = try? Data(contentsOf: url),
              let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let tokens = root["tokens"] as? [String: Any],
              let idToken = tokens["id_token"] as? String,
              let claims = claims(inJWT: idToken)
        else { return nil }

        let auth = claims["https://api.openai.com/auth"] as? [String: Any]
        return Identity(email: claims["email"] as? String, plan: auth?["chatgpt_plan_type"] as? String)
    }

    public static func subscriptionEnd(from url: URL, now: Date = Date()) -> Date? {
        guard let data = try? Data(contentsOf: url),
              let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let tokens = root["tokens"] as? [String: Any],
              let idToken = tokens["id_token"] as? String,
              let claims = claims(inJWT: idToken),
              let auth = claims["https://api.openai.com/auth"] as? [String: Any],
              let text = auth["chatgpt_subscription_active_until"] as? String
        else { return nil }
        let withFraction = ISO8601DateFormatter()
        withFraction.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        let plain = ISO8601DateFormatter()
        guard let date = withFraction.date(from: text) ?? plain.date(from: text), date > now
        else { return nil }
        return date
    }

    public static func claims(inJWT token: String) -> [String: Any]? {
        let parts = token.split(separator: ".")
        guard parts.count >= 2 else { return nil }

        var payload = String(parts[1])
            .replacingOccurrences(of: "-", with: "+")
            .replacingOccurrences(of: "_", with: "/")
        payload += String(repeating: "=", count: (4 - payload.count % 4) % 4)

        guard let data = Data(base64Encoded: payload) else { return nil }
        return try? JSONSerialization.jsonObject(with: data) as? [String: Any]
    }
}
