import Foundation
import os

extension Logger {
    /// Logs `event` with its fields as one JSON object, keys sorted.
    public func event(_ name: String, _ fields: [String: String] = [:]) {
        var payload = fields
        payload["event"] = name
        let data = try? JSONSerialization.data(withJSONObject: payload, options: [.sortedKeys])
        notice("\(String(decoding: data ?? Data(), as: UTF8.self), privacy: .public)")
    }
}
