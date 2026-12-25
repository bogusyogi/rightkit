// Headless page render in a non-persistent WKWebView that refuses private and non-loopback-start hosts.
import Foundation

/// A cancelled load is one the page replaced, for instance by a script redirect. It does not end
/// a render: the next load, or the timeout, does.
func loadWasReplaced(_ error: Error) -> Bool {
    let failure = error as NSError
    return failure.domain == NSURLErrorDomain && failure.code == NSURLErrorCancelled
}

#if os(iOS)
import WebKit

@MainActor
public final class WebKitRenderBridge: NSObject, WKNavigationDelegate {
    public nonisolated static let timeoutSeconds: UInt64 = 10
    static let settleSeconds: UInt64 = 1

    private var webView: WKWebView?
    private var continuation: CheckedContinuation<[String: String], Never>?
    private var allowedLoopbackHost: String?
    private var maxBytes = 0
    private var timeoutTask: Task<Void, Never>?
    private var settleTask: Task<Void, Never>?

    public static func render(urlString: String, maxBytes: Int) async -> [String: String] {
        let bridge = WebKitRenderBridge()
        return await bridge.run(urlString, maxBytes: maxBytes)
    }

    private func run(_ urlString: String, maxBytes: Int) async -> [String: String] {
        self.maxBytes = max(0, maxBytes)
        guard let url = URL(string: urlString),
              let scheme = url.scheme?.lowercased(), scheme == "http" || scheme == "https",
              let host = url.host?.lowercased(), !host.isEmpty
        else { return ["error": "only http(s) URLs can be rendered"] }
        if Self.isLoopback(host) { allowedLoopbackHost = host }
        guard isHostAllowed(host) else { return ["error": "refused: private or loopback host"] }

        let configuration = WKWebViewConfiguration()
        configuration.websiteDataStore = WKWebsiteDataStore.nonPersistent()
        configuration.defaultWebpagePreferences.allowsContentJavaScript = true
        let view = WKWebView(frame: CGRect(x: 0, y: 0, width: 390, height: 844), configuration: configuration)
        view.navigationDelegate = self
        webView = view

        return await withCheckedContinuation { continuation in
            self.continuation = continuation
            timeoutTask = Task { [weak self] in
                try? await Task.sleep(nanoseconds: Self.timeoutSeconds * 1_000_000_000)
                guard !Task.isCancelled else { return }
                self?.finish(["error": "timed out after \(Self.timeoutSeconds) seconds"])
            }
            view.load(URLRequest(url: url))
        }
    }

    private func finish(_ result: [String: String]) {
        guard let continuation else { return }
        self.continuation = nil
        timeoutTask?.cancel()
        settleTask?.cancel()
        webView?.stopLoading()
        webView?.navigationDelegate = nil
        webView = nil
        continuation.resume(returning: result)
    }

    private func isHostAllowed(_ host: String) -> Bool {
        if host == allowedLoopbackHost { return true }
        return !Self.isLoopback(host) && !Self.isPrivate(host)
    }

    /// A host as the two checks below compare it: no IPv6 brackets, no trailing dot
    /// (`localhost.` and `printer.local.` name the same hosts as without it).
    private static func bare(_ host: String) -> String {
        var h = host.trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
        while h.hasSuffix(".") { h.removeLast() }
        return h
    }

    static func isLoopback(_ host: String) -> Bool {
        let h = bare(host)
        if h == "localhost" || h.hasSuffix(".localhost") || h == "::1" { return true }
        return ipv4Octets(h)?.first == 127
    }

    static func isPrivate(_ host: String) -> Bool {
        let h = bare(host)
        if h.hasSuffix(".local") || h.hasSuffix(".internal") || h.hasSuffix(".lan") { return true }
        if let octets = ipv4Octets(h) {
            switch (octets[0], octets[1]) {
            case (0, _), (10, _), (192, 168), (169, 254): return true
            case (172, 16...31): return true
            case (100, 64...127): return true
            default: return false
            }
        }
        if h.contains(":") {
            return h == "::" || h.hasPrefix("fc") || h.hasPrefix("fd") || h.hasPrefix("fe80")
                || h.hasPrefix("::ffff:")
        }
        return false
    }

    private static func ipv4Octets(_ host: String) -> [Int]? {
        let parts = host.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count == 4 else { return nil }
        let values = parts.compactMap { Int($0) }
        guard values.count == 4, values.allSatisfy({ (0...255).contains($0) }) else { return nil }
        return values
    }

    public func webView(
        _ webView: WKWebView,
        decidePolicyFor navigationAction: WKNavigationAction,
        decisionHandler: @escaping @MainActor @Sendable (WKNavigationActionPolicy) -> Void
    ) {
        guard let url = navigationAction.request.url,
              let scheme = url.scheme?.lowercased(), scheme == "http" || scheme == "https",
              let host = url.host?.lowercased()
        else {
            decisionHandler(.cancel)
            if navigationAction.targetFrame?.isMainFrame ?? true {
                finish(["error": "refused: navigation to a non-http(s) URL"])
            }
            return
        }
        guard isHostAllowed(host) else {
            decisionHandler(.cancel)
            finish(["error": "refused: redirect to a private or loopback host"])
            return
        }
        decisionHandler(.allow)
    }

    public func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        settleTask?.cancel()
        settleTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: Self.settleSeconds * 1_000_000_000)
            guard !Task.isCancelled else { return }
            await self?.capture()
        }
    }

    public func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        fail(error)
    }

    public func webView(
        _ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error
    ) {
        fail(error)
    }

    private func fail(_ error: Error) {
        if loadWasReplaced(error) { return }
        finish(["error": error.localizedDescription])
    }

    private static func truncated(_ text: String, toBytes limit: Int) -> String {
        guard text.utf8.count > limit else { return text }
        var result = ""
        var used = 0
        for character in text {
            let size = String(character).utf8.count
            if used + size > limit { break }
            result.append(character)
            used += size
        }
        return result
    }

    private func capture() async {
        guard let view = webView else { return }
        do {
            let text = try await view.evaluateJavaScript("document.body ? document.body.innerText : ''") as? String ?? ""
            let title = try await view.evaluateJavaScript("document.title") as? String ?? ""
            finish([
                "finalUrl": view.url?.absoluteString ?? "",
                "title": title,
                "text": Self.truncated(text, toBytes: maxBytes)
            ])
        } catch {
            finish(["error": error.localizedDescription])
        }
    }
}
#endif
