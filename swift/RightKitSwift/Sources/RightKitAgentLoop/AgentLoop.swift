import Foundation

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

    public init(provider: any AgentProvider, ledger: BudgetLedger, model: String,
                priceInPerMTok: Double, priceOutPerMTok: Double, system: String) {
        self.provider = provider
        self.ledger = ledger
        self.model = model
        self.priceInPerMTok = priceInPerMTok
        self.priceOutPerMTok = priceOutPerMTok
        self.system = system
    }

    static func trimmed(_ turns: [AgentTurn]) -> [AgentTurn] {
        guard turns.count > maxTurnsKept else { return turns }
        var rest = Array(turns.suffix(maxTurnsKept))
        while let first = rest.first {
            if case .user = first { break }
            rest.removeFirst()
        }
        return rest.isEmpty ? turns.suffix(1).map { $0 } : rest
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
        let kept = Self.trimmed(turns)
        let worst = micro(
            inTokens: Self.worstCaseInputTokens(system: system, turns: kept, tools: tools),
            outTokens: Self.maxOutputTokens
        )
        let id = try await ledger.reserve(micro: worst)
        do {
            let reply = try await provider.complete(
                system: system, turns: kept, tools: tools, model: model, maxOutputTokens: Self.maxOutputTokens
            )
            if let input = reply.inputTokens, let output = reply.outputTokens {
                await ledger.settle(id, actualMicro: micro(inTokens: input, outTokens: output))
            } else {
                await ledger.settleUnknown(id)
            }
            return reply
        } catch let error as AgentError {
            switch error.billing {
            case .notBilled: await ledger.release(id)
            case .unknown: await ledger.settleUnknown(id)
            }
            throw error
        } catch {
            await ledger.settleUnknown(id)
            throw error
        }
    }
}
