#if os(macOS)
import AppKit
import FinderSync
import notify

/// The optional entries of a host's Finder menu. The bits are what crosses between the app and its
/// extension, set for an entry that is hidden.
public struct RightKitFinderMenuEntries: OptionSet, Equatable, Sendable {
    public let rawValue: UInt64

    public init(rawValue: UInt64) { self.rawValue = rawValue }

    public static let cut = RightKitFinderMenuEntries(rawValue: 1)
    public static let copyPath = RightKitFinderMenuEntries(rawValue: 2)
    public static let openTerminal = RightKitFinderMenuEntries(rawValue: 4)

    /// The entries a context menu offers: cutting only on selected items, nothing the person hid.
    public static func offered(onItems: Bool, hidden: RightKitFinderMenuEntries) -> RightKitFinderMenuEntries {
        let available: RightKitFinderMenuEntries = onItems ? [.cut, .copyPath, .openTerminal] : [.copyPath, .openTerminal]
        return available.subtracting(hidden)
    }
}

/// What the items of a Finder extension's context menu do. The extension keeps its titles, symbols
/// and notification names. Safe to link into an app extension.
public enum RightKitFinderMenuActions {
    /// The entries the app has hidden.
    public static func hiddenEntries(notification: String) -> RightKitFinderMenuEntries {
        RightKitFinderMenuEntries(rawValue: hiddenItems(notification: notification))
    }

    @MainActor public static func publish(cut: Bool, copyPath: Bool, openTerminal: Bool, notification: String) {
        var hidden: RightKitFinderMenuEntries = []
        if !cut { hidden.insert(.cut) }
        if !copyPath { hidden.insert(.copyPath) }
        if !openTerminal { hidden.insert(.openTerminal) }
        publishHiddenItems(hidden.rawValue, notification: notification)
    }

    /// The 64-bit state the host app published under `notification`, 0 when it published none. Hosts
    /// use one bit per hidden item.
    public static func hiddenItems(notification: String) -> UInt64 {
        var token: Int32 = 0
        guard notify_register_check(notification, &token) == 0 else { return 0 }
        defer { notify_cancel(token) }
        var state: UInt64 = 0
        _ = notify_get_state(token, &state)
        return state
    }

    /// The host app's side of `hiddenItems(notification:)`: sets the state and tells the extension.
    @MainActor public static func publishHiddenItems(_ hidden: UInt64, notification: String) {
        var token = publishTokens[notification] ?? 0
        if publishTokens[notification] == nil {
            guard notify_register_check(notification, &token) == 0 else { return }
            publishTokens[notification] = token
        }
        _ = notify_set_state(token, hidden)
        _ = notify_post(notification)
    }

    @MainActor private static var publishTokens: [String: Int32] = [:]

    /// The selection, or the folder the menu was opened in.
    public static func targets(_ controller: FIFinderSyncController = .default()) -> [URL] {
        if let selected = controller.selectedItemURLs(), !selected.isEmpty { return selected }
        return controller.targetedURL().map { [$0] } ?? []
    }

    public static func copyPaths(_ urls: [URL]) {
        let paths = urls.map(\.path)
        guard !paths.isEmpty else { return }
        let pasteboard = NSPasteboard.general
        pasteboard.clearContents()
        pasteboard.setString(paths.joined(separator: "\n"), forType: .string)
    }

    /// Puts the files on the pasteboard and tells the host app, by Darwin notification, that they were
    /// cut.
    public static func cut(_ urls: [URL], notification: String) {
        guard !urls.isEmpty else { return }
        let pasteboard = NSPasteboard.general
        pasteboard.clearContents()
        pasteboard.writeObjects(urls as [NSURL])
        CFNotificationCenterPostNotification(
            CFNotificationCenterGetDarwinNotifyCenter(),
            CFNotificationName(notification as CFString), nil, nil, true)
    }

    public static func openInTerminal(_ url: URL, bundleIdentifier: String = "com.apple.Terminal") {
        guard let terminal = NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundleIdentifier)
        else { return }
        let folder = isFolder(url) ? url : url.deletingLastPathComponent()
        NSWorkspace.shared.open([folder], withApplicationAt: terminal,
                                configuration: NSWorkspace.OpenConfiguration())
    }

    static func isFolder(_ url: URL) -> Bool {
        guard let values = try? url.resourceValues(forKeys: [.isDirectoryKey, .isPackageKey]) else {
            return url.hasDirectoryPath
        }
        return values.isDirectory == true && values.isPackage != true
    }
}

/// Has a Finder extension watch the whole startup disk and those of `volumes` that are mounted, in step
/// with mounts, for as long as it lives.
public final class RightKitFinderWatchedFolders: @unchecked Sendable {
    private let volumes: [URL]
    private var observers: [NSObjectProtocol] = []

    public init(volumes: [URL]) {
        self.volumes = volumes
        update()
        let center = NSWorkspace.shared.notificationCenter
        for name in [NSWorkspace.didMountNotification, NSWorkspace.didUnmountNotification] {
            observers.append(center.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                self?.update()
            })
        }
    }

    deinit {
        observers.forEach { NSWorkspace.shared.notificationCenter.removeObserver($0) }
    }

    private func update() {
        let mounted = volumes.filter { FileManager.default.fileExists(atPath: $0.path) }
        FIFinderSyncController.default().directoryURLs = Set([URL(fileURLWithPath: "/")] + mounted)
    }
}
#endif
