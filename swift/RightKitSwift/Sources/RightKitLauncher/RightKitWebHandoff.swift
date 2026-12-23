#if os(macOS)
import AppKit
import Foundation

public enum RightKitWebEngine: String, CaseIterable, Sendable {
    case google, bing, duckduckgo

    public var title: String {
        switch self {
        case .google: return "Google"
        case .bing: return "Bing"
        case .duckduckgo: return "DuckDuckGo"
        }
    }

    public var host: String {
        switch self {
        case .google: return "google.com"
        case .bing: return "bing.com"
        case .duckduckgo: return "duckduckgo.com"
        }
    }

    public func url(for text: String) -> URL? {
        let query = RightKitURLText.encode(text)
        switch self {
        case .google: return URL(string: "https://www.google.com/search?q=" + query)
        case .bing: return URL(string: "https://www.bing.com/search?q=" + query)
        case .duckduckgo: return URL(string: "https://duckduckgo.com/?q=" + query)
        }
    }
}

@MainActor
public enum RightKitWebSearch {
    public static let maxLength = 2_000

    public static func open(_ text: String, engine: RightKitWebEngine) {
        guard let url = engine.url(for: String(text.prefix(maxLength))) else { return }
        NSWorkspace.shared.open(url)
    }
}

/// Hands a question to the ChatGPT app when it is installed, and to chatgpt.com otherwise.
@MainActor
public enum RightKitChatGPTHandoff {
    public nonisolated static let maxLength = 14_000
    public nonisolated static let maxWebLength = 4_000

    public private(set) static var app: URL?
    private static var checked: Date?
    private static var checking = false

    public static func refreshInstalled(changed: @escaping @MainActor @Sendable () -> Void) {
        if checking { return }
        if let checked, Date().timeIntervalSince(checked) < 60 { return }
        checking = true
        DispatchQueue.global(qos: .utility).async {
            let found = findApp()
            DispatchQueue.main.async {
                MainActor.assumeIsolated {
                    checking = false
                    checked = Date()
                    let different = found != app
                    app = found
                    if different { changed() }
                }
            }
        }
    }

    private nonisolated static func findApp() -> URL? {
        guard let probe = URL(string: "codex://threads/new"),
              let found = NSWorkspace.shared.urlForApplication(toOpen: probe) else { return nil }
        let bundle = Bundle(url: found)
        let display = (bundle?.object(forInfoDictionaryKey: "CFBundleDisplayName") as? String)
            ?? (bundle?.object(forInfoDictionaryKey: "CFBundleName") as? String)
            ?? found.deletingPathExtension().lastPathComponent
        let matches = bundle?.bundleIdentifier == "com.openai.chat" || display == "ChatGPT"
            || found.deletingPathExtension().lastPathComponent == "ChatGPT"
        return matches ? found : nil
    }

    public nonisolated static func appLink(for question: String) -> URL? {
        let text = String(question.prefix(maxLength))
        return URL(string: "codex://threads/new?prompt=" + RightKitURLText.encode(text))
    }

    public nonisolated static func webLink(for question: String) -> URL? {
        let text = String(question.prefix(maxWebLength))
        return URL(string: "https://chatgpt.com/?q=" + RightKitURLText.encode(text))
    }

    @discardableResult
    public static func ask(_ question: String) -> Bool {
        if let app, let link = appLink(for: question) {
            NSWorkspace.shared.open([link], withApplicationAt: app, configuration: NSWorkspace.OpenConfiguration())
            return true
        }
        guard let link = webLink(for: question) else { return false }
        return NSWorkspace.shared.open(link)
    }
}
#endif
