import Foundation

public enum AgentJSON {
    public static func object(_ json: String) -> Any {
        (try? JSONSerialization.jsonObject(with: Data(json.utf8), options: [.fragmentsAllowed])) ?? [String: Any]()
    }

    static func data(_ value: Any, wording: AgentWording) throws -> Data {
        guard JSONSerialization.isValidJSONObject(value) else { throw AgentError.notSent(wording.requestNotBuilt) }
        return try JSONSerialization.data(withJSONObject: value)
    }

    public static func text(_ value: Any) -> String {
        guard JSONSerialization.isValidJSONObject(value),
              let data = try? JSONSerialization.data(withJSONObject: value),
              let text = String(data: data, encoding: .utf8) else { return "{}" }
        return text
    }
}

enum AgentHTTP {
    static let session: URLSession = {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.timeoutIntervalForRequest = 90
        configuration.timeoutIntervalForResource = 120
        configuration.urlCache = nil
        configuration.httpCookieStorage = nil
        configuration.httpShouldSetCookies = false
        configuration.waitsForConnectivity = false
        return URLSession(configuration: configuration)
    }()

    static func post(url: URL, headers: [String: String], body: Data, secret: String, wording: AgentWording) async throws -> Data {
        guard url.scheme?.lowercased() == "https", url.host != nil else {
            throw AgentError.notSent(wording.endpointNotHTTPS)
        }
        var request = URLRequest(url: url)
        request.httpMethod = "POST"
        request.httpBody = body
        request.setValue("application/json", forHTTPHeaderField: "content-type")
        for (name, value) in headers { request.setValue(value, forHTTPHeaderField: name) }
        let data: Data
        let response: URLResponse
        do {
            (data, response) = try await session.data(for: request)
        } catch let error as URLError {
            let neverSent: Set<URLError.Code> = [.notConnectedToInternet, .cannotFindHost, .dnsLookupFailed, .cannotConnectToHost]
            if neverSent.contains(error.code) { throw AgentError.notSent(wording.couldNotReach) }
            throw AgentError.unknownOutcome(wording.connectionEnded)
        } catch {
            throw AgentError.unknownOutcome(wording.connectionEnded)
        }
        guard let http = response as? HTTPURLResponse else { throw AgentError.malformed(wording.noHTTPAnswer) }
        guard (200..<300).contains(http.statusCode) else {
            throw AgentError.http(status: http.statusCode, message: errorMessage(data, redacting: secret))
        }
        return data
    }

    private static func errorMessage(_ data: Data, redacting secret: String) -> String {
        var text = ""
        if let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any] {
            if let error = json["error"] as? [String: Any], let message = error["message"] as? String {
                text = message
            } else if let message = json["message"] as? String {
                text = message
            }
        }
        if !secret.isEmpty { text = text.replacingOccurrences(of: secret, with: "[key]") }
        return String(text.prefix(200))
    }
}
