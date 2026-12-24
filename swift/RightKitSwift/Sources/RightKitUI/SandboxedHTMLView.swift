import Foundation

/// The only documents the preview may show: the string it was given and its inline frames.
enum SandboxedHTMLPolicy {
    static func allows(_ url: URL?) -> Bool {
        url?.absoluteString == "about:blank" || url?.absoluteString == "about:srcdoc"
    }
}

#if os(iOS)
import SwiftUI
@preconcurrency import WebKit

/// Renders one HTML string with no base URL. It never navigates to another document, but the
/// page's own requests (images, scripts, styles, fetch, sockets) still reach the network.
@MainActor
public struct SandboxedHTMLView: UIViewRepresentable {
    private let html: String

    public init(html: String) {
        self.html = html
    }

    public func makeCoordinator() -> Coordinator { Coordinator() }

    public func makeUIView(context: Context) -> WKWebView {
        let configuration = WKWebViewConfiguration()
        configuration.allowsInlineMediaPlayback = true
        let webView = WKWebView(frame: .zero, configuration: configuration)
        webView.navigationDelegate = context.coordinator
        webView.isOpaque = false
        webView.backgroundColor = .clear
        webView.scrollView.backgroundColor = .clear
        webView.loadHTMLString(html, baseURL: nil)
        return webView
    }

    public func updateUIView(_ webView: WKWebView, context: Context) {
    }

    public final class Coordinator: NSObject, WKNavigationDelegate {
        public func webView(
            _ webView: WKWebView,
            decidePolicyFor navigationAction: WKNavigationAction,
            decisionHandler: @escaping @MainActor @Sendable (WKNavigationActionPolicy) -> Void
        ) {
            // Scripts and meta refresh navigate as `.other` too, so the address decides.
            let allowed = navigationAction.navigationType == .other
                && SandboxedHTMLPolicy.allows(navigationAction.request.url)
            decisionHandler(allowed ? .allow : .cancel)
        }
    }
}
#endif
