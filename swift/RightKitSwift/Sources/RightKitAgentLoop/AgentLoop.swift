import Foundation

/// The exchange being answered (the last owner message and every call and result since) is longer than the loop
/// will send. Thrown before anything is reserved or sent; the next owner message starts a new exchange.
public struct AgentHistoryTooLong: LocalizedError, Sendable, Equatable {
    public let turns: Int
    public let limit: Int

    public var errorDescription: String? {
        "This request took \(turns) steps of history, over the limit of \(limit). Nothing more was sent. Send a new message to continue."
    }
}

/// One budgeted provider call at a time: reserves the worst case, settles the real cost, and releases or writes
/// off the reservation when the call fails. The system prompt and the prices come from the app.
public struct AgentLoop: Sendable {
    public let provider: any AgentProvider
    public let ledger: BudgetLedger
    public let model: String
    public let priceInPerMTok: Double
    public let priceOutPerMTok: Double
    public let system: String

    public static let maxOutputTokens = 1_024
    public static let maxSteps = 6
    public static let maxTurnsKept = 30
    /// How far one exchange may run past `maxTurnsKept` while it is still sent whole.
    public static let maxExchangeTurns = 120

    public init(provider: any AgentProvider, ledger: BudgetLedger, model: String,
                priceInPerMTok: Double, priceOutPerMTok: Double, system: String) {
        self.provider = provider
        self.ledger = ledger
        self.model = model
        self.priceInPerMTok = priceInPerMTok
        self.priceOutPerMTok = priceOutPerMTok
        self.system = system
    }

    /// The newest whole exchanges that fit in `maxTurnsKept`. An exchange starts at an owner message, so a tool
    /// call is never separated from its result. The last exchange is kept whole even when it is longer.
    static func trimmed(_ turns: [AgentTurn]) throws -> [AgentTurn] {
        guard turns.count > maxTurnsKept else { return turns }
        let starts = turns.indices.filter { if case .user = turns[$0] { true } else { false } }
        if let start = starts.first(where: { turns.count - $0 <= maxTurnsKept }) { return Array(turns[start...]) }
        let active = Array(turns[(starts.last ?? 0)...])
        guard active.count <= maxExchangeTurns else {
            throw AgentHistoryTooLong(turns: active.count, limit: maxExchangeTurns)
        }
        return active
    }

    static func worstCaseInputTokens(system: String, turns: [AgentTurn], tools: [AgentToolSpec]) -> Int {
        var bytes = system.utf8.count
        for turn in turns {
            switch turn {
            case .user(let text): bytes += text.utf8.count
            case .assistant(let text, let calls):
                bytes += text.utf8.count + calls.reduce(0) { $0 + $1.name.utf8.count + $1.argumentsJSON.utf8.count + 40 }
            case .toolResult(_, let name, let text): bytes += name.utf8.count + text.utf8.count + 40
            }
        }
        for tool in tools { bytes += tool.name.utf8.count + tool.description.utf8.count + tool.schemaJSON.utf8.count + 40 }
        return bytes * 2 + 1_000
    }

    private func micro(inTokens: Int, outTokens: Int) -> Int {
        Int((Double(inTokens) * priceInPerMTok + Double(outTokens) * priceOutPerMTok).rounded(.up))
    }

    public func step(turns: [AgentTurn], tools: [AgentToolSpec]) async throws -> AgentReply {
        let kept = try Self.trimmed(turns)
        let worst = micro(
            inTokens: Self.worstCaseInputTokens(system: system, turns: kept, tools: tools),
            outTokens: Self.maxOutputTokens
        )
        let id = try await ledger.reserve(micro: worst)
        let reply: AgentReply
        do {
            reply = try await provider.complete(
                system: system, turns: kept, tools: tools, model: model, maxOutputTokens: Self.maxOutputTokens
            )
        } catch {
            // The provider's failure is what the caller sees. If the ledger cannot save here, the reservation
            // stays counted at its worst case and the next reserve reports a record that will not save.
            if (error as? AgentError)?.billing == .notBilled {
                try? await ledger.release(id)
            } else {
                try? await ledger.settleUnknown(id)
            }
            throw error
        }
        // The reply is paid for, so it is returned even when the ledger cannot save: the reservation stays counted
        // at its worst case, and the next reserve reports the record that will not save.
        if let input = reply.inputTokens, let output = reply.outputTokens {
            try? await ledger.settle(id, actualMicro: micro(inTokens: input, outTokens: output))
        } else {
            try? await ledger.settleUnknown(id)
        }
        return reply
    }
}
