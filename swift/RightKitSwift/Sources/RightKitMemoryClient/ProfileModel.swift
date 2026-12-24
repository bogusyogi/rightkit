import Foundation
import Observation
import RightKitEngineClient

public struct ProfileSwitches: Decodable, Sendable {
    public let health: Bool
    public let money: Bool
}

public struct ProfileStatus: Decodable, Sendable {
    public let enabled: Bool
    public let switches: ProfileSwitches
    public let entries: Int?
    public let stale: Int?
    public let proposals: Int?
}

public struct ProfileHistory: Decodable, Sendable {
    public let value: String
}

public struct ProfileEntry: Decodable, Sendable, Identifiable {
    public let id: String
    public let area: String
    public let key: String
    public let value: String
    public let source: String
    public let sourceRef: String
    public let trueFrom: String?
    public let state: String
    public let reviewBy: String?
    public let history: [ProfileHistory]
    public let proposalId: String?

    public var rowID: String { proposalId ?? id }

    public var standing: ProfileStanding {
        switch state {
        case "confirmed": return .confirmed
        case "stale": return .stale
        default: return .other
        }
    }
}

public enum ProfileStanding: Sendable {
    case confirmed
    case stale
    case other
}

public struct ProfileList: Decodable, Sendable {
    public let entries: [ProfileEntry]
    public let proposals: [ProfileEntry]
    public let switches: ProfileSwitches

    /// The entries grouped by area, areas in name order.
    public var entriesByArea: [(area: String, entries: [ProfileEntry])] {
        Dictionary(grouping: entries, by: \.area).sorted { $0.key < $1.key }.map { (area: $0.key, entries: $0.value) }
    }
}

public struct ProfileSuggestion: Decodable, Sendable, Identifiable {
    public let proposalId: String
    public let value: String
    public let source: String

    public var id: String { proposalId }
}

public struct ProfileQuestion: Decodable, Sendable, Identifiable {
    public let area: String
    public let key: String
    public let prompt: String?
    public let reason: String
    public let current: String?
    public let proposals: [ProfileSuggestion]

    public var id: String { "\(area)/\(key)" }

    /// Whether it asks again about an entry past its review date.
    public var isReview: Bool { reason == "stale" }
}

public struct ProfileQuestions: Decodable, Sendable {
    public let questions: [ProfileQuestion]
}

public struct ProfileFiling: Decodable, Sendable {
    public let request: String
    public let summary: String
}

public struct ProfileOutcome: Decodable, Sendable {
    public let state: String
}

public struct ProfileWording: Sendable {
    public var denied: String
    public var expired: String

    public init(denied: String, expired: String) {
        self.denied = denied
        self.expired = expired
    }
}

private struct ProfileAnswerParams: Encodable, Sendable {
    let area: String
    let key: String
    let value: String
}

private struct ProfileProposalParams: Encodable, Sendable {
    let proposalId: String
}

private struct ProfileCommitParams: Encodable, Sendable {
    let proposalId: String
    let request: String
}

private struct ProfileOutcomeParams: Encodable, Sendable {
    let id: String
}

private struct ProfileLimitParams: Encodable, Sendable {
    let limit: Int
}

@MainActor
@Observable
public final class ProfileModel {
    private let engine: any EngineClient
    private let wording: ProfileWording

    public private(set) var status: ProfileStatus?
    public private(set) var list: ProfileList?
    public private(set) var questions: [ProfileQuestion] = []
    public private(set) var error: String?
    public private(set) var loading = false
    public private(set) var busyID: String?
    public var drafts: [String: String] = [:]
    public private(set) var filings: [String: ProfileFiling] = [:]

    public static let pollSeconds = 2
    public static let questionCount = 3

    public init(engine: any EngineClient, wording: ProfileWording) {
        self.engine = engine
        self.wording = wording
    }

    public func load() async {
        loading = true
        defer { loading = false }
        do {
            let next = try await engine.call("profile.status", EngineEmpty(), as: ProfileStatus.self, timeout: .seconds(10))
            status = next
            if next.enabled {
                list = try await engine.call("profile.list", EngineEmpty(), as: ProfileList.self, timeout: .seconds(10))
                let asked = try await engine.call(
                    "profile.questions", ProfileLimitParams(limit: Self.questionCount),
                    as: ProfileQuestions.self, timeout: .seconds(10)
                )
                questions = asked.questions
            } else {
                list = nil
                questions = []
            }
            error = nil
        } catch {
            self.error = EngineWire.describe(error)
        }
    }

    public func run(initialLoad: Bool) async {
        if initialLoad { await load() }
        while !Task.isCancelled {
            try? await Task.sleep(for: .seconds(Self.pollSeconds))
            if Task.isCancelled { break }
            await pollFilings()
        }
    }

    private func typedAnswer(_ question: ProfileQuestion) -> String {
        (drafts[question.id] ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
    }

    public func canAnswer(_ question: ProfileQuestion) -> Bool {
        busyID != question.id && !typedAnswer(question).isEmpty
    }

    public func answer(_ question: ProfileQuestion) async {
        let text = typedAnswer(question)
        guard !text.isEmpty else { return }
        busyID = question.id
        defer { busyID = nil }
        do {
            _ = try await engine.call(
                "profile.answer", ProfileAnswerParams(area: question.area, key: question.key, value: text),
                as: MemoryJSON.self, timeout: .seconds(10)
            )
            drafts[question.id] = ""
            await load()
        } catch {
            self.error = EngineWire.describe(error)
        }
    }

    public func reject(_ proposalID: String) async {
        busyID = proposalID
        defer { busyID = nil }
        do {
            _ = try await engine.call(
                "profile.reject", ProfileProposalParams(proposalId: proposalID),
                as: MemoryJSON.self, timeout: .seconds(10)
            )
            await load()
        } catch {
            self.error = EngineWire.describe(error)
        }
    }

    public func requestConfirm(_ proposalID: String) async {
        busyID = proposalID
        defer { busyID = nil }
        do {
            filings[proposalID] = try await engine.call(
                "profile.confirm.request", ProfileProposalParams(proposalId: proposalID),
                as: ProfileFiling.self, timeout: .seconds(10)
            )
            error = nil
        } catch {
            self.error = EngineWire.describe(error)
        }
    }

    public func pollFilings() async {
        for (proposalID, filing) in filings {
            do {
                let outcome = try await engine.call(
                    "remote.approvals.outcome", ProfileOutcomeParams(id: filing.request),
                    as: ProfileOutcome.self, timeout: .seconds(10)
                )
                switch outcome.state {
                case "approved":
                    _ = try await engine.call(
                        "profile.confirm.commit", ProfileCommitParams(proposalId: proposalID, request: filing.request),
                        as: MemoryJSON.self, timeout: .seconds(10)
                    )
                    filings[proposalID] = nil
                    await load()
                case "pending":
                    break
                case "denied":
                    filings[proposalID] = nil
                    error = wording.denied
                default:
                    filings[proposalID] = nil
                    error = wording.expired
                }
            } catch {
                self.error = EngineWire.describe(error)
            }
        }
    }
}
