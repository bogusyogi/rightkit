import Foundation

/// Untyped calls for hosts that read the engine's JSON as dictionaries. A request is a
/// `[String: Any]`, a response that is not an object reads as empty, and a field that is missing or
/// of the wrong type reads as nil. Use the typed `call(_:_:as:)` where the shape is known.
public enum EngineWire {
    /// Sends one request with a JSON-object body and returns the response as a dictionary.
    public static func call(
        _ engine: any EngineClient,
        _ method: String,
        _ params: [String: Any] = [:],
        timeout: Duration = .seconds(15)
    ) async throws -> [String: Any] {
        let body = try JSONSerialization.data(withJSONObject: params)
        let data = try await engine.call(method, params: body, timeout: timeout)
        let value = try JSONSerialization.jsonObject(with: data)
        return value as? [String: Any] ?? [:]
    }

    /// The message of an engine failure, or the error's own description for any other error.
    /// A reply that does not decode is an engine fault; the host words it from the decoding detail.
    public static func describe(_ error: any Error, unexpectedReply: (String) -> String) -> String {
        error is DecodingError ? unexpectedReply("\(error)") : describe(error)
    }

    public static func describe(_ error: any Error) -> String {
        (error as? EngineError)?.message ?? String(describing: error)
    }

    /// A non-empty string, or nil.
    public static func text(_ value: Any?) -> String? {
        guard let text = value as? String, !text.isEmpty else { return nil }
        return text
    }

    /// An integer number, or nil.
    public static func number(_ value: Any?) -> Int64? {
        if let number = value as? NSNumber { return number.int64Value }
        return nil
    }

    /// A date from a millisecond timestamp, or nil.
    public static func date(milliseconds: Int64?) -> Date? {
        milliseconds.map { Date(timeIntervalSince1970: Double($0) / 1000) }
    }
}
