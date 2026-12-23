import Foundation

/// Once-per-install bookkeeping for events that must not repeat.
public enum OnceRecord {
    /// True the first time `value` is claimed under `key`, false ever after.
    public static func claim(_ value: String, key: String, defaults: UserDefaults = .standard) -> Bool {
        var recorded = defaults.stringArray(forKey: key) ?? []
        guard !recorded.contains(value) else { return false }
        recorded.append(value)
        defaults.set(recorded, forKey: key)
        return true
    }
}

/// Fire-and-forget JSON delivery of one event. Consent is the host's check, made before this is called.
public enum JSONEventDelivery {
    public static func request(_ body: [String: Any], to endpoint: URL) -> URLRequest? {
        var request = URLRequest(url: endpoint)
        request.httpMethod = "POST"
        request.timeoutInterval = 10
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        guard let data = try? JSONSerialization.data(withJSONObject: body) else { return nil }
        request.httpBody = data
        return request
    }

    /// `onFailure` gets the HTTP status, or nil when no response arrived.
    public static func post(
        _ body: [String: Any],
        to endpoint: URL,
        session: URLSession = .shared,
        onFailure: @escaping @Sendable (Int?) -> Void
    ) {
        guard let request = request(body, to: endpoint) else { return }
        session.dataTask(with: request) { _, response, error in
            let status = (response as? HTTPURLResponse)?.statusCode
            if error == nil, let status, (200..<300).contains(status) { return }
            onFailure(status)
        }.resume()
    }
}
