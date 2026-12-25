#if os(macOS)
import AppKit
import ApplicationServices
import Carbon.HIToolbox
import CoreServices
import Foundation
import RightKitAccessibility

/// Fills `{name}` placeholders. A name with no value is left as written.
public enum RightKitLauncherTemplate {
    public static func fill(_ template: String, _ values: [String: String]) -> String {
        var output = ""
        var rest = Substring(template)
        while let open = rest.firstIndex(of: "{") {
            output += rest[..<open]
            let afterOpen = rest.index(after: open)
            guard let close = rest[afterOpen...].firstIndex(of: "}") else {
                output += rest[open...]
                rest = ""
                break
            }
            let name = String(rest[afterOpen..<close])
            if let value = values[name] {
                output += value
            } else {
                output += rest[open...close]
            }
            rest = rest[rest.index(after: close)...]
        }
        output += rest
        return output
    }

    /// Fills a quicklink. A template that starts with a URL scheme takes every value percent encoded;
    /// any other one is a file path and takes them as they are.
    static func fillTarget(_ template: String, _ values: [String: String]) -> String {
        let isURL = template.range(of: "^[A-Za-z][A-Za-z0-9+.-]+:", options: .regularExpression) != nil
        return fill(template, isURL ? values.mapValues { RightKitURLText.encode($0) } : values)
    }

    /// What typing a snippet's `keyword` inserts where it was typed: the argument left empty, the clipboard
    /// and date filled in. Nil when no snippet expands there.
    public static func typed(forKeyword keyword: String, in snippets: [RightKitLauncherSnippet],
                             clipboard: @autoclosure () -> String, date: @autoclosure () -> String) -> String? {
        guard let body = RightKitSnippetNesting.inPlaceBody(forKeyword: keyword, in: snippets) else { return nil }
        return fill(body, ["argument": "", "clipboard": clipboard(), "date": date()])
    }

    public static func today() -> String {
        Date().formatted(date: .abbreviated, time: .omitted)
    }

    @MainActor
    public static func clipboardText() -> String {
        text(on: .general)
    }

    /// Empty when the pasteboard is marked concealed or transient, as a copied password is.
    @MainActor
    static func text(on board: NSPasteboard) -> String {
        let types = (board.types ?? []).map(\.rawValue)
        guard RightKitPasteboardCapture.privateTypes.isDisjoint(with: types) else { return "" }
        return board.string(forType: .string) ?? ""
    }
}

public enum RightKitURLText {
    public static func encode(_ text: String) -> String {
        text.addingPercentEncoding(withAllowedCharacters: unreserved) ?? text
    }

    private static let unreserved = CharacterSet(
        charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-._~")
}

@MainActor
public enum RightKitLauncherActions {
    public static func copy(_ text: String, to pasteboard: NSPasteboard = .general) {
        pasteboard.clearContents()
        pasteboard.setString(text, forType: .string)
    }

    /// Brings `app` forward and posts Command V. Does nothing without Accessibility trust.
    public static func sendPaste(into app: NSRunningApplication?) {
        guard RightKitAXTrust.isTrusted() else { return }
        app?.activate()
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.12) {
            let source = CGEventSource(stateID: .combinedSessionState)
            for down in [true, false] {
                let event = CGEvent(keyboardEventSource: source, virtualKey: CGKeyCode(kVK_ANSI_V), keyDown: down)
                event?.flags = .maskCommand
                event?.post(tap: .cghidEventTap)
            }
        }
    }

    /// Opens a URL when the text has a scheme, and a file path otherwise.
    public static func open(_ target: String) {
        if let url = URL(string: target), let scheme = url.scheme, scheme.count > 1 {
            NSWorkspace.shared.open(url)
        } else {
            NSWorkspace.shared.open(URL(fileURLWithPath: (target as NSString).expandingTildeInPath))
        }
    }

    public static func encode(_ text: String) -> String {
        RightKitURLText.encode(text)
    }
}

public enum RightKitSystemDictionary {
    public static func definition(of word: String) -> String? {
        guard let unmanaged = DCSCopyTextDefinition(nil, word as CFString,
                                                    CFRange(location: 0, length: (word as NSString).length))
        else { return nil }
        let text = unmanaged.takeRetainedValue() as String
        return text.isEmpty ? nil : text
    }

    @MainActor
    public static func open(_ word: String) {
        guard let encoded = word.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed),
              let url = URL(string: "dict://" + encoded) else { return }
        NSWorkspace.shared.open(url)
    }
}

@MainActor
public enum RightKitRunningApps {
    public static func running() -> [NSRunningApplication] {
        let me = ProcessInfo.processInfo.processIdentifier
        return NSWorkspace.shared.runningApplications
            .filter { $0.activationPolicy == .regular && $0.processIdentifier != me && $0.bundleURL != nil }
            .sorted { ($0.localizedName ?? "") < ($1.localizedName ?? "") }
    }

    /// Opens the app at `url`, or shows or hides it when it is already running.
    public static func toggle(_ url: URL) {
        let target = url.resolvingSymlinksInPath().path
        guard let app = NSWorkspace.shared.runningApplications.first(where: {
            $0.bundleURL?.resolvingSymlinksInPath().path == target
        }) else {
            NSWorkspace.shared.open(url)
            return
        }
        if app.isActive {
            app.hide()
        } else {
            app.unhide()
            app.activate()
        }
    }

    public static func quitAll() {
        for app in running() { app.terminate() }
    }
}
#endif
