import Foundation

#if os(macOS)
import AppKit
import CoreGraphics

/// Turns the displays off from a shortcut, without any keep-awake: every key has to be up, input has
/// to stay quiet for a moment, a new key or a pointer move cancels, and a repeat does nothing. The
/// rules are those of `rightkit-desktop-tweaks` `display_off`.
@MainActor
public final class RightKitDisplayOff {
    public enum Outcome: Equatable, Sendable {
        case requested, observedOff, notObserved, woke, cancelled
        case failed(String)
    }

    public static let actionID = "display.sleep"

    private static let settle: TimeInterval = 0.3
    private static let releaseLimit: TimeInterval = 5
    private static let pointerSlop: CGFloat = 8

    private static let observeLimit: UInt64 = 5_000_000_000

    private enum Phase { case idle, firing, slept, observing, off }

    private var pending: Task<Void, Never>?
    private var expiry: Task<Void, Never>?
    private var phase = Phase.idle
    private var report: (@MainActor (Outcome) -> Void)?
    private var observers: [NSObjectProtocol] = []

    public init() {}

    public func request(report: @escaping @MainActor (Outcome) -> Void) {
        guard pending == nil, phase != .observing else { return }
        watch()
        phase = .idle
        self.report = report
        pending = Task { [weak self] in
            guard let outcome = await self?.run() else { return }
            self?.pending = nil
            self?.finish(outcome)
        }
    }

    private func watch() {
        guard observers.isEmpty else { return }
        let center = NSWorkspace.shared.notificationCenter
        observers = [
            center.addObserver(forName: NSWorkspace.screensDidSleepNotification, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.screensSlept() }
            },
            center.addObserver(forName: NSWorkspace.screensDidWakeNotification, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.screensWoke() }
            },
        ]
    }

    private func finish(_ outcome: Outcome) {
        report?(outcome)
        guard outcome == .requested else {
            phase = .idle
            return
        }
        if phase == .slept {
            phase = .off
            report?(.observedOff)
            return
        }
        phase = .observing
        expiry = Task { [weak self] in
            guard (try? await Task.sleep(nanoseconds: Self.observeLimit)) != nil else { return }
            self?.expired()
        }
    }

    private func expired() {
        guard phase == .observing else { return }
        phase = .idle
        report?(.notObserved)
    }

    private func screensSlept() {
        if phase == .firing {
            phase = .slept
        } else if phase == .observing {
            expiry?.cancel()
            phase = .off
            report?(.observedOff)
        }
    }

    private func screensWoke() {
        if phase == .slept {
            phase = .firing
        } else if phase == .off {
            phase = .idle
            report?(.woke)
        }
    }

    private func run() async -> Outcome {
        let start = ProcessInfo.processInfo.systemUptime
        while Self.keyDown() {
            guard ProcessInfo.processInfo.systemUptime - start < Self.releaseLimit, await Self.pause() else { return .cancelled }
        }
        let quiet = ProcessInfo.processInfo.systemUptime
        let from = NSEvent.mouseLocation
        while ProcessInfo.processInfo.systemUptime - quiet < Self.settle {
            guard await Self.pause(), !Self.keyDown() else { return .cancelled }
            let at = NSEvent.mouseLocation
            guard abs(at.x - from.x) <= Self.pointerSlop, abs(at.y - from.y) <= Self.pointerSlop else { return .cancelled }
        }
        phase = .firing
        let result = await Task.detached {
            RightKitBoundedProcess.run(
                executable: URL(fileURLWithPath: "/usr/bin/pmset"), arguments: ["displaysleepnow"], timeout: 5)
        }.value
        return result.succeeded ? .requested : .failed(result.launchError ?? result.stderr)
    }

    private static func pause() async -> Bool {
        (try? await Task.sleep(nanoseconds: 20_000_000)) != nil
    }

    /// Key codes 0 to 127, without caps lock, which stays down in this state while it is on.
    private static func keyDown() -> Bool {
        (0..<128).contains { code in
            code != 57 && CGEventSource.keyState(.combinedSessionState, key: CGKeyCode(code))
        }
    }
}
#endif
