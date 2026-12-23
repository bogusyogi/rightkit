import Foundation

/// The body of Claude's usage endpoint. Labels and display rows are the host's.
public struct ClaudeUsageResponse: Decodable, Equatable, Sendable {
    public struct Limit: Decodable, Equatable, Sendable {
        public let kind: String
        public let percent: Double
        public let resetsAt: Date?
        public let scope: Scope?

        private enum CodingKeys: String, CodingKey {
            case kind, percent, resetsAt, scope
        }

        public init(from decoder: Decoder) throws {
            let container = try decoder.container(keyedBy: CodingKeys.self)
            kind = try container.decode(String.self, forKey: .kind)
            percent = try container.decode(Double.self, forKey: .percent)
            resetsAt = try container.decodeIfPresent(Date.self, forKey: .resetsAt)
            scope = try? container.decodeIfPresent(Scope.self, forKey: .scope)
        }
    }

    public struct Scope: Decodable, Equatable, Sendable {
        public struct Model: Decodable, Equatable, Sendable { public let displayName: String? }
        public let model: Model?
    }

    public struct Window: Decodable, Equatable, Sendable {
        public let utilization: Double
        public let resetsAt: Date?
    }

    public struct Spend: Decodable, Equatable, Sendable {
        public struct Amount: Decodable, Equatable, Sendable {
            public let amountMinor: Double?
            public let currency: String?
            public let exponent: Int?

            public var value: Double? {
                guard let amountMinor else { return nil }
                return amountMinor / pow(10, Double(exponent ?? 2))
            }
        }

        public let enabled: Bool?
        public let used: Amount?
        public let limit: Amount?
    }

    public let limits: [Limit]?
    public let fiveHour: Window?
    public let sevenDay: Window?
    public let cedarEmber: ClaudeResetCredits?
    public let reportsResetCredits: Bool
    public let spend: Spend?
    public let recognised: Bool

    private enum CodingKeys: String, CodingKey {
        case limits, fiveHour, sevenDay, cedarEmber, spend
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        recognised = [CodingKeys.limits, .fiveHour, .sevenDay].contains { container.contains($0) }
        limits = try container.decodeIfPresent([Limit].self, forKey: .limits)
        fiveHour = try container.decodeIfPresent(Window.self, forKey: .fiveHour)
        sevenDay = try container.decodeIfPresent(Window.self, forKey: .sevenDay)
        reportsResetCredits = container.contains(.cedarEmber)
            && (try? container.decodeNil(forKey: .cedarEmber)) == false
        cedarEmber = try? container.decodeIfPresent(ClaudeResetCredits.self, forKey: .cedarEmber)
        spend = try? container.decodeIfPresent(Spend.self, forKey: .spend)
    }

    public static let decoder: JSONDecoder = {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let withFraction = ISO8601DateFormatter()
        withFraction.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        let plain = ISO8601DateFormatter()
        plain.formatOptions = [.withInternetDateTime]
        decoder.dateDecodingStrategy = .custom { decoder in
            let text = try decoder.singleValueContainer().decode(String.self)
            if let date = withFraction.date(from: text) ?? plain.date(from: text) { return date }
            throw DecodingError.dataCorrupted(
                .init(codingPath: decoder.codingPath, debugDescription: "Unparseable date \(text)")
            )
        }
        return decoder
    }()

    public static func duration(forKind kind: String) -> TimeInterval? {
        if kind == "session" { return 5 * 3600 }
        if kind.hasPrefix("weekly_") { return 7 * 86400 }
        return nil
    }
}
