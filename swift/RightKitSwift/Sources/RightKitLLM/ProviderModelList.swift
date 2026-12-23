// The model ids a provider account can use, read from its models endpoint. The host words `Failure`.
import Foundation

public enum ProviderModelList {
    public enum Failure: Error, Equatable, Sendable {
        case invalidBaseURL
        case noResponse
        /// `detail` is the provider's own message, at most 200 characters.
        case status(code: Int, detail: String?)
        case unreadable
    }

    /// The ids containing `query`, ignoring case; a blank query keeps them all. `excluded` is never listed.
    public static func matching(_ models: [String], query: String, excluding excluded: String? = nil) -> [String] {
        let listed = models.filter { $0 != excluded }
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !needle.isEmpty else { return listed }
        return listed.filter { $0.localizedCaseInsensitiveContains(needle) }
    }

    /// Providers mark a model they do not charge for in its id.
    public static func isFree(_ modelID: String) -> Bool { modelID.localizedCaseInsensitiveContains("free") }

    public static func fetch(
        wireProtocol: ProviderAccount.WireProtocol,
        baseURL: String,
        apiKey: String
    ) async throws -> [String] {
        var trimmed = baseURL.trimmingCharacters(in: .whitespaces)
        while trimmed.hasSuffix("/") { trimmed.removeLast() }

        var request: URLRequest
        switch wireProtocol {
        case .openai:
            guard let url = URL(string: "\(trimmed)/models") else {
                throw Failure.invalidBaseURL
            }
            request = URLRequest(url: url)
            request.setValue("Bearer \(apiKey)", forHTTPHeaderField: "Authorization")
        case .anthropic:
            guard let url = URL(string: "\(trimmed)/v1/models") else {
                throw Failure.invalidBaseURL
            }
            request = URLRequest(url: url)
            request.setValue(apiKey, forHTTPHeaderField: "x-api-key")
            request.setValue("2023-06-01", forHTTPHeaderField: "anthropic-version")
        }
        request.timeoutInterval = 15

        let (data, response) = try await URLSession.shared.data(for: request)
        guard let http = response as? HTTPURLResponse else {
            throw Failure.noResponse
        }
        guard (200..<300).contains(http.statusCode) else {
            let body = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
            let detail = (body?["error"] as? [String: Any])?["message"] as? String
                ?? body?["message"] as? String
            throw Failure.status(code: http.statusCode, detail: detail.map { String($0.prefix(200)) })
        }

        struct Entry: Decodable { let id: String }
        struct Envelope: Decodable { let data: [Entry] }
        guard let envelope = try? JSONDecoder().decode(Envelope.self, from: data) else {
            throw Failure.unreadable
        }
        return envelope.data.map(\.id).sorted()
    }
}
