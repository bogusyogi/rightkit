import Foundation

/// Codex's usage and reset-credit responses. Labels and display rows are the host's.
public enum CodexUsagePayload {
    public enum Group: Sendable { case spark, codeReview }

    public struct Window: Equatable, Sendable {
        public let id: String
        public let group: Group?
        /// "primary" or "secondary": which window this is when it states no length.
        public let fallback: String
        public let usedFraction: Double
        public let resetsAt: Date?
        public let duration: Double?

        public var length: Length {
            let seconds = duration ?? 0
            guard seconds > 0 else {
                return fallback == "primary" ? .unstatedPrimary : .unstatedSecondary
            }
            let minutes = seconds / 60
            if minutes < 60 { return .minutes(Int(minutes)) }
            if minutes < 60 * 24 { return .hours(Int(minutes / 60)) }
            let days = Int((minutes / (60 * 24)).rounded())
            switch days {
            case 7:  return .week
            case 30: return .month
            default: return .days(days)
            }
        }
    }

    /// How long a window lasts, in the largest unit that fits.
    public enum Length: Equatable, Sendable {
        case minutes(Int)
        case hours(Int)
        case days(Int)
        case week
        case month
        /// The window states no length and is the first or the second of its pair.
        case unstatedPrimary
        case unstatedSecondary
    }

    public struct CreditWindow: Equatable, Sendable {
        public let usedFraction: Double
        public let remaining: Int?
        public let used: Int?
        public let resetsAt: Date?
    }

    public struct Reading: Equatable, Sendable {
        public let windows: [Window]
        public let creditLimit: CreditWindow?
    }

    public enum Balance: Equatable, Sendable {
        case unlimited
        case amount(Double)
    }

    /// The body is not JSON.
    public struct Unreadable: Error {}

    private struct Response: Decodable {
        let rate_limit: RateLimit?
        let plan_type: String?
        let additional_rate_limits: [AdditionalRateLimit]
        let code_review_rate_limit: RateLimit?
        let spend_control: SpendControl?
        let credits: CreditBalance?

        private enum CodingKeys: String, CodingKey {
            case rate_limit
            case plan_type
            case additional_rate_limits
            case code_review_rate_limit
            case spend_control
            case credits
        }

        init(from decoder: Decoder) throws {
            let container = try decoder.container(keyedBy: CodingKeys.self)
            rate_limit = try? container.decodeIfPresent(RateLimit.self, forKey: .rate_limit)
            plan_type = try? container.decodeIfPresent(String.self, forKey: .plan_type)
            let extras = (try? container.decodeIfPresent(
                [FailableAdditionalRateLimit].self, forKey: .additional_rate_limits
            )) ?? []
            additional_rate_limits = extras.compactMap(\.value)
            code_review_rate_limit = try? container.decodeIfPresent(
                RateLimit.self, forKey: .code_review_rate_limit
            )
            spend_control = try? container.decodeIfPresent(SpendControl.self, forKey: .spend_control)
            credits = try? container.decodeIfPresent(CreditBalance.self, forKey: .credits)
        }
    }

    private struct CreditBalance: Decodable {
        let has_credits: Bool?
        let unlimited: Bool?
        let balance: Double?

        private enum CodingKeys: String, CodingKey { case has_credits, unlimited, balance }

        init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            has_credits = try? c.decodeIfPresent(Bool.self, forKey: .has_credits)
            unlimited = try? c.decodeIfPresent(Bool.self, forKey: .unlimited)
            if let d = try? c.decodeIfPresent(Double.self, forKey: .balance) {
                balance = d
            } else if let s = try? c.decodeIfPresent(String.self, forKey: .balance) {
                balance = Double(s)
            } else {
                balance = nil
            }
        }
    }

    private struct SpendControl: Decodable {
        let individual_limit: CreditLimit?
    }

    private struct CreditLimit: Decodable {
        let limit: Double?
        let used: Double?
        let used_percent: Double?
        let reset_at: Double?

        private enum CodingKeys: String, CodingKey { case limit, used, used_percent, reset_at }

        init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            func number(_ key: CodingKeys) -> Double? {
                if let d = try? c.decodeIfPresent(Double.self, forKey: key) { return d }
                if let s = try? c.decodeIfPresent(String.self, forKey: key) { return Double(s) }
                return nil
            }
            limit = number(.limit); used = number(.used); used_percent = number(.used_percent); reset_at = number(.reset_at)
        }
    }

    private struct RateLimit: Decodable {
        let primary_window: RawWindow?
        let secondary_window: RawWindow?

        private enum CodingKeys: String, CodingKey {
            case primary_window, secondary_window
        }

        init(from decoder: Decoder) throws {
            let container = try decoder.container(keyedBy: CodingKeys.self)
            primary_window = try? container.decode(RawWindow.self, forKey: .primary_window)
            secondary_window = try? container.decode(RawWindow.self, forKey: .secondary_window)
        }
    }

    private struct AdditionalRateLimit: Decodable {
        let limit_name: String?
        let metered_feature: String?
        let rate_limit: RateLimit?
    }

    private struct FailableAdditionalRateLimit: Decodable {
        let value: AdditionalRateLimit?
        init(from decoder: Decoder) throws {
            value = try? AdditionalRateLimit(from: decoder)
        }
    }

    private struct RawWindow: Decodable {
        let limit_window_seconds: Double?
        let used_percent: Double?
        let reset_at: Double?
        let reset_after_seconds: Double?

        private enum CodingKeys: String, CodingKey {
            case limit_window_seconds, used_percent, reset_at, reset_after_seconds
        }

        init(from decoder: Decoder) throws {
            let container = try decoder.container(keyedBy: CodingKeys.self)
            limit_window_seconds = Self.number(container, .limit_window_seconds)
            used_percent = Self.number(container, .used_percent)
            reset_at = Self.number(container, .reset_at)
            reset_after_seconds = Self.number(container, .reset_after_seconds)
        }

        private static func number(_ container: KeyedDecodingContainer<CodingKeys>,
                                   _ key: CodingKeys) -> Double? {
            try? container.decode(Double.self, forKey: key)
        }
    }

    private struct ResetCreditsResponse: Decodable {
        let credits: [ResetCredit]
        let availableCount: Int?

        private enum CodingKeys: String, CodingKey {
            case credits
            case available_count
        }

        init(from decoder: Decoder) throws {
            let container = try decoder.container(keyedBy: CodingKeys.self)
            availableCount = try? container.decode(Int.self, forKey: .available_count)
            let items = (try? container.decode([FailableResetCredit].self, forKey: .credits)) ?? []
            credits = items.compactMap(\.value)
        }
    }

    private struct FailableResetCredit: Decodable {
        let value: ResetCredit?
        init(from decoder: Decoder) throws {
            value = try? ResetCredit(from: decoder)
        }
    }

    private struct ResetCredit: Decodable {
        let id: String
        let status: String
        let expiresAt: Date?

        private enum CodingKeys: String, CodingKey {
            case id
            case status
            case expires_at
        }

        init(from decoder: Decoder) throws {
            let container = try decoder.container(keyedBy: CodingKeys.self)
            id = try container.decodeIfPresent(String.self, forKey: .id) ?? ""
            status = try container.decodeIfPresent(String.self, forKey: .status) ?? ""
            if let text = try? container.decode(String.self, forKey: .expires_at) {
                expiresAt = parseISO8601(text)
            } else {
                expiresAt = nil
            }
        }
    }

    /// - Returns: the metered windows in display order; `creditLimit` only when there are none.
    public static func reading(from data: Data, now: Date = Date(),
                               includeExtras: Bool = true) throws -> Reading {
        let response = try JSONDecoder().decode(Response.self, from: data)

        var windows: [Window] = []
        for (id, raw) in [("primary", response.rate_limit?.primary_window),
                          ("secondary", response.rate_limit?.secondary_window)] {
            guard let raw else { continue }
            if let item = window(id: id, from: raw, fallback: id, now: now) {
                windows.append(item)
            }
        }
        if includeExtras {
            for extra in response.additional_rate_limits where isSpark(extra) {
                appendExtra(
                    extra.rate_limit,
                    primaryID: "spark",
                    secondaryID: "spark-secondary",
                    group: .spark,
                    now: now,
                    to: &windows
                )
            }
            appendExtra(
                response.code_review_rate_limit,
                primaryID: "code-review",
                secondaryID: "code-review-secondary",
                group: .codeReview,
                now: now,
                to: &windows
            )
        }
        var creditLimit: CreditWindow?
        if windows.isEmpty, let credit = response.spend_control?.individual_limit,
           let pct = credit.used_percent {
            let resets = credit.reset_at.map { Date(timeIntervalSince1970: $0) }
            creditLimit = CreditWindow(
                usedFraction: min(max(pct / 100, 0), 1),
                remaining: credit.limit.flatMap { l in credit.used.map { Int((l - $0).rounded()) } },
                used: credit.used.map { Int($0.rounded()) },
                resetsAt: resets)
        }
        return Reading(windows: windows, creditLimit: creditLimit)
    }

    /// The prepaid credit balance, when the account has one to show.
    public static func creditBalance(from data: Data) -> Balance? {
        guard let credits = (try? JSONDecoder().decode(Response.self, from: data))?.credits
        else { return nil }
        if credits.unlimited == true { return .unlimited }
        guard let balance = credits.balance, balance > 0 || credits.has_credits == true
        else { return nil }
        return .amount(balance)
    }

    public static func planType(from data: Data) -> String? {
        (try? JSONDecoder().decode(Response.self, from: data))?.plan_type
    }

    public static func resetCredits(from data: Data) throws -> UsageResetCredits {
        let response: ResetCreditsResponse
        do {
            response = try JSONDecoder().decode(ResetCreditsResponse.self, from: data)
        } catch {
            if (try? JSONSerialization.jsonObject(with: data)) != nil {
                return UsageResetCredits(availableCount: 0, credits: [])
            }
            throw Unreadable()
        }

        let credits = response.credits.map {
            UsageResetCredits.Credit(id: $0.id, status: $0.status, expiresAt: $0.expiresAt)
        }
        let availableCount = response.availableCount
            ?? credits.filter { $0.status == "available" }.count
        return UsageResetCredits(availableCount: availableCount, credits: credits)
    }

    private static func parseISO8601(_ text: String) -> Date? {
        let fractional = ISO8601DateFormatter()
        fractional.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        if let date = fractional.date(from: text) { return date }
        return ISO8601DateFormatter().date(from: text)
    }

    private static func window(
        id: String,
        group: Group? = nil,
        from raw: RawWindow,
        fallback: String,
        now: Date
    ) -> Window? {
        guard let percent = raw.used_percent else { return nil }
        let resetsAt = raw.reset_at.map { Date(timeIntervalSince1970: $0) }
            ?? raw.reset_after_seconds.map { now.addingTimeInterval($0) }
        return Window(
            id: id,
            group: group,
            fallback: fallback,
            usedFraction: percent / 100,
            resetsAt: resetsAt,
            duration: raw.limit_window_seconds
        )
    }

    private static func appendExtra(
        _ rateLimit: RateLimit?,
        primaryID: String,
        secondaryID: String,
        group: Group,
        now: Date,
        to windows: inout [Window]
    ) {
        appendUnique(id: primaryID, window: rateLimit?.primary_window,
                     group: group, fallback: "primary", now: now, to: &windows)
        appendUnique(id: secondaryID, window: rateLimit?.secondary_window,
                     group: group, fallback: "secondary", now: now, to: &windows)
    }

    private static func appendUnique(
        id: String,
        window raw: RawWindow?,
        group: Group,
        fallback: String,
        now: Date,
        to windows: inout [Window]
    ) {
        guard let raw, !windows.contains(where: { $0.id == id }) else { return }
        guard let item = window(id: id, group: group, from: raw,
                                     fallback: fallback, now: now) else { return }
        windows.append(item)
    }

    private static func isSpark(_ extra: AdditionalRateLimit) -> Bool {
        [extra.limit_name, extra.metered_feature].contains { name in
            name?.range(of: "spark", options: .caseInsensitive) != nil
        }
    }
}
