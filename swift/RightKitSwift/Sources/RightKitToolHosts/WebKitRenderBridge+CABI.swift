// The C callback face of the headless render, for engines that call it off the main thread.
#if os(iOS)
import Foundation

private final class WebKitRenderResultBox: @unchecked Sendable {
    private let lock = NSLock()
    private var stored: [String: String]?

    func set(_ value: [String: String]) {
        lock.lock()
        stored = value
        lock.unlock()
    }

    var value: [String: String]? {
        lock.lock()
        defer { lock.unlock() }
        return stored
    }
}

extension WebKitRenderBridge {
    /// Blocks the calling thread until the render finishes. The returned string is owned by the caller
    /// and released with `freeResponse`.
    public nonisolated static func respond(
        to url: UnsafePointer<CChar>?, maxBytes: Int
    ) -> UnsafeMutablePointer<CChar>? {
        guard let url else { return encodedResponse(["error": "url is required"]) }
        guard !Thread.isMainThread else {
            return encodedResponse(["error": "render must not run on the main thread"])
        }
        let urlString = String(cString: url)
        let box = WebKitRenderResultBox()
        let done = DispatchSemaphore(value: 0)
        Task { @MainActor in
            box.set(await WebKitRenderBridge.render(urlString: urlString, maxBytes: maxBytes))
            done.signal()
        }
        let limit = Double(WebKitRenderBridge.timeoutSeconds) + 5
        guard done.wait(timeout: .now() + limit) == .success, let result = box.value else {
            return encodedResponse(["error": "render did not complete"])
        }
        return encodedResponse(result)
    }

    public nonisolated static func freeResponse(_ responseJSON: UnsafeMutablePointer<CChar>?) {
        free(responseJSON)
    }

    private nonisolated static func encodedResponse(_ value: [String: String]) -> UnsafeMutablePointer<CChar>? {
        var object: [String: Any] = [:]
        if let error = value["error"] {
            object = ["ok": false, "error": error]
        } else {
            object = [
                "ok": true,
                "finalUrl": value["finalUrl"] ?? "",
                "title": value["title"] ?? "",
                "text": value["text"] ?? ""
            ]
        }
        guard let data = try? JSONSerialization.data(withJSONObject: object),
              let json = String(data: data, encoding: .utf8)
        else { return nil }
        return strdup(json)
    }
}
#endif
