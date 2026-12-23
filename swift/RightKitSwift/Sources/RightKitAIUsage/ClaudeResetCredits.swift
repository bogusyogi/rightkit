import Foundation

public struct ClaudeResetCredits: Decodable, Equatable, Sendable {
    public struct Grant: Decodable, Equatable, Sendable {
        public let id: String
        public let resetsLeft: Int
        public let startsAt: Date
        public let endsAt: Date
        public let paused: Bool
    }

    public let eligible: Bool
    public let ineligibleReason: String?
    public let grants: [Grant]

    private enum CodingKeys: String, CodingKey {
        case eligible, ineligibleReason, grants
    }

    private struct GrantEntry: Decodable {
        let value: Grant?
        init(from decoder: Decoder) throws {
            value = try? Grant(from: decoder)
        }
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        eligible = try container.decode(Bool.self, forKey: .eligible)
        ineligibleReason = try? container.decodeIfPresent(String.self, forKey: .ineligibleReason)
        grants = try container.decode([GrantEntry].self, forKey: .grants).compactMap(\.value)
    }

    public func credits(at now: Date) -> UsageResetCredits? {
        if !eligible && ineligibleReason == "surface" { return nil }
        let available = eligible ? grants.filter {
            $0.resetsLeft > 0 && !$0.paused && $0.startsAt <= now && $0.endsAt > now
        } : []
        var count = 0
        for grant in available {
            let (total, overflow) = count.addingReportingOverflow(grant.resetsLeft)
            guard !overflow else { return nil }
            count = total
        }
        return UsageResetCredits(availableCount: count, credits: available.map {
            .init(id: $0.id, status: "available", expiresAt: $0.endsAt, count: $0.resetsLeft)
        })
    }
}
