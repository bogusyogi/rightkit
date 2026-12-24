#if os(macOS)
import AppKit
import Combine
import RightKitAccessibility
import RightKitOverlay

/// Watches whether the front app fills a display. With Accessibility it listens to that app's
/// windows; without it, it polls. The window list is read off the main thread, so ``isFullScreen`` is
/// the last answer and `onCheck` follows when a new one differs.
@MainActor
public final class RightKitFullScreenWatcher {
    let visibleFrameIgnoring: Set<String>
    private let pollInterval: TimeInterval
    private let secondLook: TimeInterval
    private let screen: () -> NSScreen?
    private let onCheck: () -> Void

    private var cache: (screen: NSScreen?, value: Bool)?
    private var isRefreshing = false
    private var refreshAgain = false
    private var isStarted = false
    private var subscriptions = Set<AnyCancellable>()
    private var poll: Timer?
    private var followUp: DispatchWorkItem?
    private var observer: RightKitAXObserver?
    private var listener: Task<Void, Never>?

    /// Off, it reads only when the front app or the Space changes.
    public var isEnabled = true {
        didSet {
            guard isStarted else { return }
            if isEnabled {
                if poll == nil { watch() }
            } else {
                stopPolling()
                stopObserving()
            }
        }
    }

    /// - Parameters:
    ///   - visibleFrameIgnoring: as in ``RightKitOverlayFullScreen/context(on:ignoringBundleIDs:geometryIgnoring:visibleFrameIgnoring:)``.
    ///     Finder unless given: a large Finder window or the Desktop passes for full screen there.
    ///   - secondLook: when to read again after a change, for an app that has not finished its own.
    ///   - screen: the display to watch, asked for at every reading.
    ///   - onCheck: ``isFullScreen`` may have changed.
    public init(visibleFrameIgnoring: Set<String> = ["com.apple.finder"], pollInterval: TimeInterval = 5, secondLook: TimeInterval = 0.35,
                screen: @escaping () -> NSScreen?, onCheck: @escaping () -> Void) {
        self.visibleFrameIgnoring = visibleFrameIgnoring
        self.pollInterval = pollInterval
        self.secondLook = secondLook
        self.screen = screen
        self.onCheck = onCheck
    }

    public var isFullScreen: Bool {
        if cache?.screen !== screen() { refresh() }
        return cache?.value ?? false
    }

    public func start() {
        isStarted = true
        watch()
        let center = NSWorkspace.shared.notificationCenter
        for name in [NSWorkspace.activeSpaceDidChangeNotification, NSWorkspace.didActivateApplicationNotification] {
            center.publisher(for: name)
                .sink { [weak self] _ in MainActor.assumeIsolated { self?.mayHaveChanged() } }
                .store(in: &subscriptions)
        }
    }

    public func stop() {
        isStarted = false
        subscriptions.removeAll()
        stopPolling()
        followUp?.cancel()
        followUp = nil
        stopObserving()
    }

    /// The front app, the Space or the displays changed.
    public func mayHaveChanged() {
        check()
        observeFrontApp()
        followUp?.cancel()
        followUp = nil
        guard observer == nil else { return }
        let work = DispatchWorkItem { [weak self] in
            MainActor.assumeIsolated { self?.check() }
        }
        followUp = work
        DispatchQueue.main.asyncAfter(deadline: .now() + secondLook, execute: work)
    }

    private func check() {
        refresh()
        onCheck()
    }

    private func watch() {
        if isEnabled { observeFrontApp() } else { stopPolling() }
        refresh()
    }

    // MARK: Reading

    private func refresh() {
        guard !isRefreshing else {
            refreshAgain = true
            return
        }
        let screen = self.screen()
        let own = Bundle.main.bundleIdentifier
        guard let target = screen ?? NSScreen.main,
              own != nil || NSWorkspace.shared.frontmostApplication?.bundleIdentifier != nil,
              let context = RightKitOverlayFullScreen.context(
                  on: target,
                  ignoringBundleIDs: Set([own].compactMap { $0 }),
                  visibleFrameIgnoring: visibleFrameIgnoring
              ) else {
            publish(false, screen: screen)
            return
        }
        if !context.needsWindowList {
            publish(context.visibleFrameCoversScreen, screen: screen)
            return
        }
        isRefreshing = true
        DispatchQueue.global(qos: .utility).async { [weak self] in
            let value = RightKitOverlayFullScreen.evaluate(context, windows: RightKitOverlayFullScreen.onScreenWindows())
            DispatchQueue.main.async {
                MainActor.assumeIsolated { self?.finishRefresh(value, screen: screen) }
            }
        }
    }

    private func finishRefresh(_ value: Bool, screen: NSScreen?) {
        isRefreshing = false
        publish(value, screen: screen)
        if refreshAgain {
            refreshAgain = false
            refresh()
        }
    }

    private func publish(_ value: Bool, screen: NSScreen?) {
        let changed = cache?.value != value
        cache = (screen, value)
        if changed { onCheck() }
    }

    // MARK: Watching the front app

    private func observeFrontApp() {
        defer { syncPoll() }
        guard isEnabled, RightKitAXTrust.isTrusted(),
              let app = NSWorkspace.shared.frontmostApplication,
              app.processIdentifier != ProcessInfo.processInfo.processIdentifier
        else { return }
        if let observer, observer.pid == app.processIdentifier { return }
        stopObserving()
        let next = RightKitAXObserver(pid: app.processIdentifier)
        guard (try? next.start()) != nil else { return }
        observer = next
        listener = Task { [weak self] in
            for await _ in next.events {
                guard let self, self.isEnabled else { continue }
                self.check()
            }
        }
    }

    private func stopObserving() {
        listener?.cancel()
        listener = nil
        observer?.stop()
        observer = nil
    }

    private func syncPoll() {
        guard isEnabled, observer == nil else {
            stopPolling()
            return
        }
        guard poll == nil else { return }
        let timer = Timer(timeInterval: pollInterval, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self, self.isEnabled else { return }
                self.check()
            }
        }
        timer.tolerance = pollInterval / 4
        RunLoop.main.add(timer, forMode: .common)
        poll = timer
    }

    private func stopPolling() {
        poll?.invalidate()
        poll = nil
    }
}
#endif
