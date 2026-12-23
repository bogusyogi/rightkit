#if os(macOS)
import AppKit
import ApplicationServices
import RightKitAccessibility
import RightKitOverlay

@MainActor
public final class RightKitAutoQuit {
    private static let debounce: TimeInterval = 1.5
    private let neverQuit: Set<String>

    private var bundleIDs: Set<String> = []
    private var observers: [pid_t: RightKitAXObserver] = [:]
    private var listeners: [pid_t: Task<Void, Never>] = [:]
    private var pending: [pid_t: DispatchWorkItem] = [:]
    private var workspaceTokens: [NSObjectProtocol] = []

    public var isRunning: Bool { !workspaceTokens.isEmpty }

    public init(neverQuit: Set<String>) {
        self.neverQuit = neverQuit
    }

    public func start(bundleIDs: [String]) {
        self.bundleIDs = Set(bundleIDs).subtracting(neverQuit)
        if workspaceTokens.isEmpty {
            let center = NSWorkspace.shared.notificationCenter
            workspaceTokens.append(center.addObserver(
                forName: NSWorkspace.didLaunchApplicationNotification, object: nil, queue: .main
            ) { [weak self] note in
                guard let app = note.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication
                else { return }
                MainActor.assumeIsolated { self?.attachIfListed(app) }
            })
            workspaceTokens.append(center.addObserver(
                forName: NSWorkspace.didTerminateApplicationNotification, object: nil, queue: .main
            ) { [weak self] note in
                guard let app = note.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication
                else { return }
                MainActor.assumeIsolated { self?.detach(app.processIdentifier) }
            })
        }
        for pid in Array(observers.keys) {
            let id = NSRunningApplication(processIdentifier: pid)?.bundleIdentifier
            if id == nil || !self.bundleIDs.contains(id!) { detach(pid) }
        }
        for app in NSWorkspace.shared.runningApplications { attachIfListed(app) }
    }

    public func stop() {
        let center = NSWorkspace.shared.notificationCenter
        workspaceTokens.forEach { center.removeObserver($0) }
        workspaceTokens.removeAll()
        for pid in Array(observers.keys) { detach(pid) }
        pending.values.forEach { $0.cancel() }
        pending.removeAll()
        bundleIDs.removeAll()
    }

    private func attachIfListed(_ app: NSRunningApplication) {
        guard let id = app.bundleIdentifier, bundleIDs.contains(id),
              app.activationPolicy == .regular, observers[app.processIdentifier] == nil
        else { return }
        let pid = app.processIdentifier
        let observer = RightKitAXObserver(
            pid: pid,
            notifications: [RightKitAXNotifications.windowCreated, RightKitAXNotifications.focusedWindowChanged])
        guard (try? observer.start()) != nil else { return }
        observers[pid] = observer
        listeners[pid] = Task { [weak self] in
            for await event in observer.events { self?.windowEvent(pid: pid, name: event.notification) }
        }
    }

    private func detach(_ pid: pid_t) {
        pending[pid]?.cancel()
        pending[pid] = nil
        listeners.removeValue(forKey: pid)?.cancel()
        observers.removeValue(forKey: pid)?.stop()
    }

    private func windowEvent(pid: pid_t, name: String) {
        guard observers[pid] != nil else { return }
        if name == RightKitAXNotifications.windowCreated {
            pending[pid]?.cancel()
            pending[pid] = nil
            return
        }
        pending[pid]?.cancel()
        let work = DispatchWorkItem { [weak self] in
            MainActor.assumeIsolated { self?.quitIfFinished(pid) }
        }
        pending[pid] = work
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.debounce, execute: work)
    }

    private func quitIfFinished(_ pid: pid_t) {
        pending[pid] = nil
        guard let app = NSRunningApplication(processIdentifier: pid), !app.isTerminated,
              app.isFinishedLaunching, app.activationPolicy == .regular,
              let id = app.bundleIdentifier, bundleIDs.contains(id), !neverQuit.contains(id)
        else { return }
        let application = RightKitAXElement.application(pid: pid, messagingTimeout: 0.25)
        guard let windows = try? application.value(kAXWindowsAttribute) as? [AXUIElement], windows.isEmpty else { return }
        guard !Self.hasAnyWindow(pid) else { return }
        app.terminate()
    }

    private static func hasAnyWindow(_ pid: pid_t) -> Bool {
        RightKitAllSpacesWindows.contains(ownerPID: pid, layer: 0) { width, height in
            (width ?? 100) >= 40 && (height ?? 100) >= 40
        } ?? true
    }
}
#endif
