import Foundation

/// The OpenAI chat-completions protocol with function tools. Any compatible endpoint works; the endpoint and the
/// wording come from the app.
public struct OpenAICompatProvider: AgentProvider {
    public let apiKey: String
    public let endpoint: String
    public let wording: AgentWording

    public init(apiKey: String, endpoint: String, wording: AgentWording) {
        self.apiKey = apiKey
        self.endpoint = endpoint
        self.wording = wording
    }

    public func complete(system: String, turns: [AgentTurn], tools: [AgentToolSpec], model: String,
                         maxOutputTokens: Int) async throws -> AgentReply {
        var messages: [[String: Any]] = [["role": "system", "content": system]]
        for turn in turns {
            switch turn {
            case .user(let text):
                messages.append(["role": "user", "content": text])
            case .assistant(let text, let calls):
                var message: [String: Any] = ["role": "assistant", "content": text]
                if !calls.isEmpty {
                    message["tool_calls"] = calls.map {
                        ["id": $0.id, "type": "function",
                         "function": ["name": $0.name, "arguments": $0.argumentsJSON]] as [String: Any]
                    }
                }
                messages.append(message)
            case .toolResult(let id, _, let text):
                messages.append(["role": "tool", "tool_call_id": id, "content": text])
            }
        }
        guard let url = URL(string: endpoint) else { throw AgentError.notSent(wording.endpointNotWebAddress) }
        var body: [String: Any] = ["model": model, "messages": messages]
        body[url.host == "api.openai.com" ? "max_completion_tokens" : "max_tokens"] = maxOutputTokens
        if !tools.isEmpty {
            body["tools"] = tools.map {
                ["type": "function",
                 "function": ["name": $0.name, "description": $0.description,
                              "parameters": AgentJSON.object($0.schemaJSON)] as [String: Any]] as [String: Any]
            }
        }
        let data = try await AgentHTTP.post(
            url: url,
            headers: ["authorization": "Bearer \(apiKey)"],
            body: try AgentJSON.data(body, wording: wording),
            secret: apiKey,
            wording: wording
        )
        guard let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let choice = (json["choices"] as? [[String: Any]])?.first,
              let message = choice["message"] as? [String: Any] else {
            throw AgentError.malformed(wording.noChoicesInAnswer)
        }
        var calls: [AgentToolCall] = []
        for call in message["tool_calls"] as? [[String: Any]] ?? [] {
            guard let id = call["id"] as? String, let function = call["function"] as? [String: Any],
                  let name = function["name"] as? String else { continue }
            calls.append(AgentToolCall(id: id, name: name, argumentsJSON: function["arguments"] as? String ?? "{}"))
        }
        let usage = json["usage"] as? [String: Any]
        return AgentReply(text: message["content"] as? String ?? "", calls: calls,
                          inputTokens: usage?["prompt_tokens"] as? Int,
                          outputTokens: usage?["completion_tokens"] as? Int)
    }
}
