import Foundation
import Observation
import RightKitEngineClient

public struct SettingsClaudeMovePlan: Decodable, Sendable, Equatable, Identifiable {
    public var from: String
    public var to: String
    public var wouldAdd: Int
    public var wouldUpdateIfNewer: Int
    public var planId: String
    public var targetRunning: Bool
    public var id: String { planId }

    public enum CodingKeys: String, CodingKey {
        case from, to
        case wouldAdd = "would_add"
        case wouldUpdateIfNewer = "would_update_if_newer"
        case planId = "plan_id"
        case targetRunning = "target_running"
    }

    public init(from: String, to: String, wouldAdd: Int, wouldUpdateIfNewer: Int, planId: String, targetRunning: Bool) {
        self.from = from
        self.to = to
        self.wouldAdd = wouldAdd
        self.wouldUpdateIfNewer = wouldUpdateIfNewer
        self.planId = planId
        self.targetRunning = targetRunning
    }
}

public struct SettingsClaudeScan: Decodable, Sendable, Equatable {
    public struct Account: Decodable, Sendable, Equatable, Identifiable {
        public var account: String
        public var name: String
        public var chats: Int
        public var id: String { account }

        public init(account: String, name: String, chats: Int) {
            self.account = account
            self.name = name
            self.chats = chats
        }
    }

    public struct Root: Decodable, Sendable, Equatable, Identifiable {
        public var dir: String
        public var profile: String?
        public var signedIn: String?
        public var accounts: [Account]
        public var id: String { dir }

        public enum CodingKeys: String, CodingKey {
            case dir, profile, accounts
            case signedIn = "signed_in"
        }

        public init(dir: String, profile: String? = nil, signedIn: String? = nil, accounts: [Account]) {
            self.dir = dir
            self.profile = profile
            self.signedIn = signedIn
            self.accounts = accounts
        }
    }

    public var roots: [Root]
    public var warnings: [String]

    public init(roots: [Root], warnings: [String]) {
        self.roots = roots
        self.warnings = warnings
    }
}

public struct SettingsClaudeElsewhere: Decodable, Sendable, Equatable {
    public struct Limit: Decodable, Sendable, Equatable {
        public var label: String
        public var usedPercent: Double

        public enum CodingKeys: String, CodingKey {
            case label
            case usedPercent = "used_percent"
        }

        public var wholePercent: Int { Int(usedPercent.rounded()) }

        public init(label: String, usedPercent: Double) {
            self.label = label
            self.usedPercent = usedPercent
        }
    }

    public struct Account: Decodable, Sendable, Equatable, Identifiable {
        public var id: String
        public var label: String
        public var ageSeconds: Int?
        public var limits: [Limit]

        public enum CodingKeys: String, CodingKey {
            case id, label, limits
            case ageSeconds = "age_seconds"
        }

        public var ageMinutes: Int? { ageSeconds.map { $0 / 60 } }

        public init(id: String, label: String, ageSeconds: Int? = nil, limits: [Limit]) {
            self.id = id
            self.label = label
            self.ageSeconds = ageSeconds
            self.limits = limits
        }
    }

    public struct Computer: Decodable, Sendable, Equatable {
        public var name: String
        public var claudeAccounts: [Account]
        public var error: String?

        public init(name: String, claudeAccounts: [Account], error: String? = nil) {
            self.name = name
            self.claudeAccounts = claudeAccounts
            self.error = error
        }
    }

    public var computers: [Computer]

    public init(computers: [Computer]) {
        self.computers = computers
    }
}

private struct SettingsClaudeMoveApplied: Decodable, Sendable {
    var filesChanged: Int?
    enum CodingKeys: String, CodingKey { case filesChanged = "files_changed" }
}

private struct SettingsClaudeMoveApply: Encodable, Sendable {
    var planId: String
}

/// Drives the Claude chat move: the accounts found on this computer, the offers to move chats
/// between them, the other computers' readings, and the move itself.
///
/// The host passes `describeMove`, which words the result line shown after a move.
@MainActor
@Observable
public final class SettingsClaudeMoveModel {
    private let engine: any EngineClient
    private let describeMove: @Sendable (SettingsClaudeMovePlan, Int) -> String

    public private(set) var offers: [SettingsClaudeMovePlan] = []
    public private(set) var scan: SettingsClaudeScan?
    public private(set) var scanFailure: String?
    public private(set) var computers: [SettingsClaudeElsewhere.Computer] = []
    public private(set) var computersFailure: String?
    public var message: String?
    /// The plan waiting for a yes. The offers stay as they are while one waits.
    public private(set) var pending: SettingsClaudeMovePlan?

    public init(engine: any EngineClient, describeMove: @escaping @Sendable (SettingsClaudeMovePlan, Int) -> String) {
        self.engine = engine
        self.describeMove = describeMove
    }

    public func follow() async {
        while !Task.isCancelled {
            await loadScan()
            await load()
            await loadComputers()
            try? await Task.sleep(for: .seconds(30))
        }
    }

    private func loadScan() async {
        do {
            scan = try await engine.call("claude_accounts_found", EngineEmpty(), as: SettingsClaudeScan?.self, timeout: .seconds(30))
            scanFailure = nil
        } catch {
            if !Task.isCancelled { scanFailure = SettingsFormat.describe(error) }
        }
    }

    private func loadComputers() async {
        do {
            computers = try await engine.call("device.claude_usage", EngineEmpty(), as: SettingsClaudeElsewhere.self, timeout: .seconds(100)).computers
            computersFailure = nil
        } catch {
            if !Task.isCancelled { computersFailure = SettingsFormat.describe(error) }
        }
    }

    public func load() async {
        if pending != nil { return }
        offers = (try? await engine.call("claude_move_offers", EngineEmpty(), as: [SettingsClaudeMovePlan].self, timeout: .seconds(30))) ?? []
    }

    /// A running target account keeps its chats: it has to be closed first.
    public static func canMove(_ plan: SettingsClaudeMovePlan) -> Bool { !plan.targetRunning }

    public func ask(_ plan: SettingsClaudeMovePlan) {
        guard Self.canMove(plan) else { return }
        pending = plan
    }

    public func cancel() { pending = nil }

    public func confirm(_ plan: SettingsClaudeMovePlan) async {
        pending = nil
        await apply(plan)
    }

    private func apply(_ plan: SettingsClaudeMovePlan) async {
        do {
            let done = try await engine.call(
                "claude_move_apply", SettingsClaudeMoveApply(planId: plan.planId),
                as: SettingsClaudeMoveApplied.self, timeout: .seconds(120))
            message = describeMove(plan, done.filesChanged ?? 0)
        } catch {
            message = SettingsFormat.describe(error)
        }
        await load()
    }
}
