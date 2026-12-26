import Foundation
import Observation

/// The agent's setup as it is being edited: the key, the spending caps and what came of the last change.
@MainActor @Observable
public final class AgentSetupForm {
    public var keyText = ""
    public private(set) var hasKey = false
    public var dailyText = ""
    public var monthlyText = ""
    public private(set) var message: String?

    private let badCaps: String

    public init(badCaps: String) {
        self.badCaps = badCaps
    }

    public var canSaveKey: Bool { !keyText.isEmpty }

    public func refreshKey<Responses>(_ agent: AgentModel<Responses>, kind: AgentProviderKind?) {
        hasKey = kind.map { agent.keys.hasKey($0) } ?? false
    }

    public func saveKey<Responses>(_ agent: AgentModel<Responses>, for kind: AgentProviderKind) {
        guard canSaveKey else { return }
        let typed = keyText
        keyText = ""
        Task {
            message = await agent.saveKey(typed, for: kind)
            hasKey = agent.keys.hasKey(kind)
        }
    }

    public func removeKey<Responses>(_ agent: AgentModel<Responses>, for kind: AgentProviderKind) {
        Task {
            message = await agent.removeKey(for: kind)
            hasKey = message != nil
        }
    }

    public func load<Responses>(_ agent: AgentModel<Responses>, kind: AgentProviderKind?) async {
        await agent.refresh()
        refreshKey(agent, kind: kind)
        if let budget = agent.budget {
            dailyText = budget.dailyCapCents.map { Self.dollarText($0) } ?? ""
            monthlyText = budget.monthlyCapCents.map { Self.dollarText($0) } ?? ""
        }
    }

    public func saveCaps<Responses>(_ agent: AgentModel<Responses>, kind: AgentProviderKind?) {
        guard let daily = Self.cents(dailyText), let monthly = Self.cents(monthlyText) else {
            message = badCaps
            return
        }
        Task {
            message = await agent.setCaps(dailyCents: daily, monthlyCents: monthly)
            if message == nil { await load(agent, kind: kind) }
        }
    }

    public func resetUnreadableBudget<Responses>(_ agent: AgentModel<Responses>) {
        Task { message = await agent.resetUnreadableBudget() }
    }

    public static func cents(_ text: String) -> Int? {
        guard let value = Double(text.trimmingCharacters(in: .whitespaces).replacingOccurrences(of: ",", with: ".")),
              value > 0, value < 100_000 else { return nil }
        return Int((value * 100).rounded())
    }

    public static func dollarText(_ cents: Int) -> String { String(format: "%.2f", Double(cents) / 100) }
}

extension AgentPreferences {
    /// The host the requests for this provider go to.
    public func endpointHost(for kind: AgentProviderKind) -> String? {
        URL(string: endpointURL(for: kind))?.host
    }
}

extension AgentBlocklistRules {
    /// The names in a comma-separated list, as typed.
    public static func names(in text: String) -> [String] {
        text.split(separator: ",").map(String.init)
    }
}
