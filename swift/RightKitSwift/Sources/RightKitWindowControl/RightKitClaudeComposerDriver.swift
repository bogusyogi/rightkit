#if os(macOS)
import AppKit
import ApplicationServices
import Carbon.HIToolbox
import RightKitAccessibility

/// One request to type a message into a Claude Desktop chat.
public struct RightKitTypingJob: Sendable {
    public let url: URL
    public let name: String
    public let recordFile: String
    public let text: String

    public init?(_ request: [String: Any]) {
        guard request["app"] as? String == "claude",
              let link = request["url"] as? String,
              link.hasPrefix("claude://code/continue?session=local_"),
              let url = URL(string: link),
              let text = request["text"] as? String, !text.isEmpty
        else { return nil }
        self.url = url
        self.name = (request["name"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        self.recordFile = request["recordFile"] as? String ?? ""
        self.text = text
    }
}

public struct RightKitTypingResult: Sendable, Equatable {
    public let state: String
    public let reason: String

    public static let typed = RightKitTypingResult(state: "typed", reason: "")
    public static let notUnderstood = RightKitTypingResult.fallback("the typing request was not understood")
    static func fallback(_ reason: String) -> RightKitTypingResult { RightKitTypingResult(state: "fallback", reason: reason) }
    static func waiting(_ reason: String) -> RightKitTypingResult { RightKitTypingResult(state: "waiting", reason: reason) }
    static func busy(_ reason: String) -> RightKitTypingResult { RightKitTypingResult(state: "busy", reason: reason) }
    static func unknown(_ reason: String) -> RightKitTypingResult { RightKitTypingResult(state: "unknown", reason: reason) }
}

/// Types one message into Claude Desktop's composer through Accessibility and sends it. It never
/// overwrites a draft, gives up while the keyboard is in use, and reports `unknown` whenever it cannot
/// tell whether the message left.
public enum RightKitClaudeComposerDriver {
    public static let bundleID = "com.anthropic.claudefordesktop"
    private static let quiet: TimeInterval = 2
    private static let nodeLimit = 5000

    /// `hostName` names the calling app in the reason given when it lacks Accessibility permission.
    public static func run(_ job: RightKitTypingJob, hostName: String) async -> RightKitTypingResult {
        guard RightKitAXTrust.isTrusted() else {
            return .fallback("\(hostName) does not have Accessibility permission on this Mac")
        }
        guard let app = NSRunningApplication.runningApplications(withBundleIdentifier: bundleID)
            .first(where: { !$0.isTerminated }), let appURL = app.bundleURL
        else {
            return .fallback("Claude Desktop is not running")
        }
        guard await keyboardQuiet(within: 4) else {
            return .busy("you were typing on this Mac")
        }
        let previous = NSWorkspace.shared.frontmostApplication
        let result = await typeIntoChat(job, app: app, appURL: appURL)
        if let previous, previous.processIdentifier != app.processIdentifier,
           NSWorkspace.shared.frontmostApplication?.processIdentifier == app.processIdentifier {
            previous.activate()
        }
        return result
    }

    private static func typeIntoChat(_ job: RightKitTypingJob, app: NSRunningApplication, appURL: URL) async -> RightKitTypingResult {
        let pid = app.processIdentifier
        let openedMs = Date().timeIntervalSince1970 * 1000
        let configuration = NSWorkspace.OpenConfiguration()
        configuration.activates = false
        do {
            _ = try await NSWorkspace.shared.open([job.url], withApplicationAt: appURL, configuration: configuration)
        } catch {
            return .fallback("Claude Desktop did not take the link that shows this chat")
        }
        guard await chatShown(recordFile: job.recordFile, since: openedMs - 1500, within: 5) else {
            return .fallback("Claude Desktop did not confirm that it is showing this chat")
        }

        let root = RightKitAXElement.application(pid: pid, messagingTimeout: 0.6)
        try? root.set("AXManualAccessibility", to: kCFBooleanTrue)
        var whyNot = "composer not found: Claude Desktop shows no composer that takes text"
        guard let composer = await waitFor(within: 5, { () -> RightKitAXElement? in
            let resolved = resolveComposer(root, chatName: job.name)
            if resolved.element == nil { whyNot = resolved.reason }
            return resolved.element
        }) else {
            return .fallback(whyNot)
        }
        guard let before = text(of: composer) else {
            return .fallback("Claude Desktop's composer could not be read")
        }
        guard before.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            return .waiting("the chat's composer already holds a draft")
        }
        guard keyboardQuietNow(0.8) else {
            return .busy("you started typing on this Mac")
        }

        do {
            try composer.set("AXValue", to: job.text as CFString)
        } catch {
            return .fallback("Claude Desktop would not take text in its composer")
        }
        try? await Task.sleep(nanoseconds: 400_000_000)
        guard let typed = text(of: composer), normalise(typed) == normalise(job.text) else {
            _ = clear(composer)
            return .fallback("Claude Desktop's composer did not keep the text")
        }

        switch await submit(composer: composer, root: root, pid: pid) {
        case .unavailable:
            let cleared = clear(composer)
            return .fallback(cleared
                ? "Claude Desktop's send button was not available"
                : "Claude Desktop's send button was not available (the text is left in the composer as a draft)")
        case .uncertain:
            return await settleAfterSubmitError(job, composer: composer, root: root)
        case .sent:
            break
        }

        let until = Date().addingTimeInterval(4)
        var lastSeen: String?
        while Date() < until {
            try? await Task.sleep(nanoseconds: 400_000_000)
            guard let now = readComposer(root, composer) else { continue }
            lastSeen = now.value
            if now.value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return .typed }
            if normalise(now.value) != normalise(job.text) {
                return .unknown("the composer changed after the send")
            }
        }
        guard let lastSeen else {
            return .unknown("Claude Desktop's composer could not be read after the send")
        }
        if normalise(lastSeen) == normalise(job.text) {
            if let again = readComposer(root, composer), normalise(again.value) == normalise(job.text),
               clear(again.element) {
                return .fallback("Claude Desktop did not send it (the text stayed in the composer)")
            }
        }
        return .unknown("Claude Desktop's composer did not settle after the send")
    }

    private static func settleAfterSubmitError(_ job: RightKitTypingJob, composer: RightKitAXElement,
                                               root: RightKitAXElement) async -> RightKitTypingResult {
        let until = Date().addingTimeInterval(2)
        var holds = false
        repeat {
            try? await Task.sleep(nanoseconds: 300_000_000)
            guard let now = readComposer(root, composer) else { holds = false; continue }
            if normalise(now.value) != normalise(job.text) {
                return .unknown("Claude Desktop may have sent it (the send button reported an error and the composer changed)")
            }
            holds = true
        } while Date() < until
        guard holds, let last = readComposer(root, composer), normalise(last.value) == normalise(job.text) else {
            return .unknown("Claude Desktop's send button reported an error and the composer could not be read afterwards")
        }
        if clear(last.element) {
            return .fallback("Claude Desktop's send button reported an error and the text stayed in the composer")
        }
        return .unknown("Claude Desktop's send button reported an error and the text could not be taken back out")
    }

    private enum SubmitResult {
        case sent
        case unavailable
        case uncertain
    }

    private static func submit(composer: RightKitAXElement, root: RightKitAXElement, pid: pid_t) async -> SubmitResult {
        let until = Date().addingTimeInterval(1.2)
        while Date() < until {
            if let button = sendButton(near: composer), button.bool("AXEnabled") != false {
                do {
                    try button.perform("AXPress")
                    return .sent
                } catch {
                    return .uncertain
                }
            }
            try? await Task.sleep(nanoseconds: 200_000_000)
        }
        guard NSWorkspace.shared.frontmostApplication?.processIdentifier == pid,
              keyboardQuietNow(0.8),
              (try? composer.set("AXFocused", to: kCFBooleanTrue)) != nil,
              let focused = root.element("AXFocusedUIElement"), focused == composer
        else { return .unavailable }
        let source = CGEventSource(stateID: .combinedSessionState)
        for down in [true, false] {
            guard let event = CGEvent(keyboardEventSource: source, virtualKey: CGKeyCode(kVK_Return), keyDown: down) else {
                return down ? .unavailable : .uncertain
            }
            event.postToPid(pid)
        }
        return .sent
    }

    private static func sendButton(near composer: RightKitAXElement) -> RightKitAXElement? {
        var container = composer.element("AXParent")
        var depth = 0
        while let element = container, depth < 8 {
            var found: RightKitAXElement?
            walk(element, limit: 600) { node in
                guard node.role == "AXButton" else { return false }
                let labels = [node.title, node.string("AXDescription"), node.string("AXHelp")]
                    .compactMap { $0?.trimmingCharacters(in: .whitespaces).lowercased() }
                if labels.contains(where: { $0 == "send" || $0.hasPrefix("send message") }) {
                    found = node
                    return true
                }
                return false
            }
            if let found { return found }
            container = element.element("AXParent")
            depth += 1
        }
        return nil
    }

    private struct ComposerCandidate {
        let element: RightKitAXElement
        let window: RightKitAXElement
    }

    private static func candidates(_ root: RightKitAXElement) -> (list: [ComposerCandidate], complete: Bool) {
        var found: [ComposerCandidate] = []
        var complete = true
        for window in root.windows {
            let walked = walk(window, limit: nodeLimit) { node in
                guard node.role == "AXTextArea", node.bool("AXEnabled") != false,
                      node.isSettable("AXValue"), let frame = node.frame,
                      frame.width > 60, frame.height > 10
                else { return false }
                found.append(ComposerCandidate(element: node, window: window))
                return false
            }
            if !walked { complete = false }
        }
        return (found, complete)
    }

    private static func resolveComposer(_ root: RightKitAXElement, chatName: String) -> (element: RightKitAXElement?, reason: String) {
        let (all, complete) = candidates(root)
        guard complete else {
            return (nil, "composer search incomplete: Claude Desktop's window tree was too large or could not be read in full")
        }
        guard let only = all.first else {
            return (nil, "composer not found: Claude Desktop shows no composer that takes text")
        }
        guard all.count == 1 else {
            return (nil, "composer ambiguous: Claude Desktop shows \(all.count) composers that take text (split panes or other windows)")
        }
        let focused = root.focusedWindow
        guard focused == only.window || only.window.bool("AXMain") == true else {
            return (nil, "composer not found: it is not in the window Claude Desktop reports as focused")
        }
        if !chatName.isEmpty,
           let title = only.window.title?.trimmingCharacters(in: .whitespacesAndNewlines), !title.isEmpty,
           !title.localizedCaseInsensitiveContains(chatName) {
            return (nil, "composer not found: the window title does not name this chat")
        }
        return (only.element, "")
    }

    private static func readComposer(_ root: RightKitAXElement, _ composer: RightKitAXElement) -> (element: RightKitAXElement, value: String)? {
        if let value = text(of: composer) { return (composer, value) }
        let (all, complete) = candidates(root)
        guard complete, all.count == 1, let value = text(of: all[0].element) else { return nil }
        return (all[0].element, value)
    }

    @discardableResult
    private static func walk(_ start: RightKitAXElement, limit: Int, _ visit: (RightKitAXElement) -> Bool) -> Bool {
        var queue = [start]
        var index = 0
        var complete = true
        while index < queue.count, index < limit {
            let node = queue[index]
            index += 1
            if visit(node) { return complete }
            guard queue.count < limit else { complete = false; continue }
            guard let children = node.elementsIfReadable("AXChildren") else { complete = false; continue }
            queue.append(contentsOf: children)
        }
        return complete && index >= queue.count
    }

    private static func text(of element: RightKitAXElement) -> String? {
        if let value = element.string("AXValue") { return value }
        return element.int("AXNumberOfCharacters") == 0 ? "" : nil
    }

    private static func clear(_ element: RightKitAXElement) -> Bool {
        try? element.set("AXValue", to: "" as CFString)
        return text(of: element)?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == true
    }

    private static func normalise(_ text: String) -> String {
        text.replacingOccurrences(of: "\r\n", with: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private static func keyboardQuietNow(_ seconds: TimeInterval) -> Bool {
        CGEventSource.secondsSinceLastEventType(.combinedSessionState, eventType: .keyDown) >= seconds
    }

    private static func keyboardQuiet(within seconds: TimeInterval) async -> Bool {
        let until = Date().addingTimeInterval(seconds)
        while Date() < until {
            if keyboardQuietNow(quiet) { return true }
            try? await Task.sleep(nanoseconds: 300_000_000)
        }
        return keyboardQuietNow(quiet)
    }

    private static func waitFor<T>(within seconds: TimeInterval, _ find: () -> T?) async -> T? {
        let until = Date().addingTimeInterval(seconds)
        repeat {
            if let found = find() { return found }
            try? await Task.sleep(nanoseconds: 400_000_000)
        } while Date() < until
        return nil
    }

    private static func chatShown(recordFile: String, since: Double, within seconds: TimeInterval) async -> Bool {
        guard !recordFile.isEmpty else { return false }
        let found: Bool? = await waitFor(within: seconds) {
            guard let data = FileManager.default.contents(atPath: recordFile),
                  let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                  let focused = (object["lastFocusedAt"] as? NSNumber)?.doubleValue, focused >= since
            else { return nil }
            return true
        }
        return found == true
    }
}
#endif
