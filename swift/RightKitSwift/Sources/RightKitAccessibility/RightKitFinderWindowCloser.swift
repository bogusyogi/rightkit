#if os(macOS)
import AppKit
import ApplicationServices

public enum RightKitFinderWindowCloser {
    private static let finderID = "com.apple.finder"
    private static let patience: TimeInterval = 3

    @MainActor
    public static func closeWindows(forVolume mount: URL, onGaveUp: @MainActor () -> Void) async {
        guard RightKitAXTrust.isTrusted(),
              let finder = NSRunningApplication.runningApplications(withBundleIdentifier: finderID).first
        else { return }
        let root = mount.standardizedFileURL.resolvingSymlinksInPath().path
        let name = (try? mount.resourceValues(forKeys: [.volumeNameKey]))?.volumeName
            ?? mount.lastPathComponent
        let observer = RightKitAXObserver(pid: finder.processIdentifier, notifications: [
            RightKitAXNotifications.windowCreated,
            RightKitAXNotifications.focusedWindowChanged,
            RightKitAXNotifications.titleChanged,
        ])
        guard (try? observer.start()) != nil else { return }
        let deadline = Task {
            try? await Task.sleep(nanoseconds: UInt64(patience * 1_000_000_000))
            observer.stop()
        }
        defer { deadline.cancel(); observer.stop() }
        if await Task.detached(priority: .utility, operation: { closeMatching(root: root, name: name) }).value { return }
        for await _ in observer.events {
            if await Task.detached(priority: .utility, operation: { closeMatching(root: root, name: name) }).value { return }
        }
        onGaveUp()
    }

    @MainActor
    public static func releaseVolume(_ mount: URL, onGaveUp: @MainActor () -> Void) async {
        guard RightKitAXTrust.isTrusted() else { return }
        let root = mount.standardizedFileURL.resolvingSymlinksInPath().path
        let name = (try? mount.resourceValues(forKeys: [.volumeNameKey]))?.volumeName
            ?? mount.lastPathComponent
        let hasWindows = await Task.detached(priority: .utility, operation: {
            !matchingWindows(root: root, name: name).isEmpty
        }).value
        guard hasWindows else { return }
        await closeWindows(forVolume: mount, onGaveUp: onGaveUp)
    }

    private static func closeMatching(root: String, name: String) -> Bool {
        var closed = false
        for window in matchingWindows(root: root, name: name) {
            if (try? RightKitAXWindowAction.close(window)) != nil { closed = true }
        }
        return closed
    }

    private static func matchingWindows(root: String, name: String) -> [RightKitAXElement] {
        guard let finder = NSRunningApplication.runningApplications(withBundleIdentifier: finderID).first
        else { return [] }
        let app = RightKitAXElement.application(pid: finder.processIdentifier, messagingTimeout: 1)
        guard let list = try? app.value(kAXWindowsAttribute) as? [AXUIElement] else { return [] }
        return list.map(RightKitAXElement.init).filter { matches($0, root: root, name: name) }
    }

    private static func matches(_ window: RightKitAXElement, root: String, name: String) -> Bool {
        if let text = window.string(kAXDocumentAttribute), !text.isEmpty {
            let path = URL(string: text)?.standardizedFileURL.resolvingSymlinksInPath().path
                ?? URL(fileURLWithPath: text).standardizedFileURL.resolvingSymlinksInPath().path
            return path == root
        }
        guard let text = window.title else { return false }
        return text == name
    }
}
#endif
