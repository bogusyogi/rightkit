import Foundation

#if os(macOS)
import AppKit
import Carbon.HIToolbox
import CoreGraphics
import RightKitAccessibility

/// An app known to take a key. The host supplies the list.
public struct RightKitHotkeyKnownApp: Sendable {
    public let name: String
    public let bundleIDs: [String]

    public init(name: String, bundleIDs: [String]) {
        self.name = name
        self.bundleIDs = bundleIDs
    }
}

/// One entry of the system's symbolic hot key table, with the name the host shows for it.
public struct RightKitSymbolicHotkey: Sendable {
    public let id: String
    public let name: String

    public init(id: String, name: String) {
        self.id = id
        self.name = name
    }
}

public struct RightKitHotkeyHolder: Equatable, Sendable {
    public let name: String
    /// `running` for an open app, `system` for an enabled system shortcut.
    public let source: String

    public init(name: String, source: String) {
        self.name = name
        self.source = source
    }
}

public enum RightKitHotkeyHolders {
    /// Who else answers `combo`: the known apps that are running, and the listed system shortcuts that
    /// are enabled on the same key.
    @MainActor
    public static func holders(
        of combo: RightKitHotkeyCombo, knownApps: [RightKitHotkeyKnownApp], systemShortcuts: [RightKitSymbolicHotkey]
    ) -> [RightKitHotkeyHolder] {
        var found: [RightKitHotkeyHolder] = []
        let running = NSWorkspace.shared.runningApplications
        for entry in knownApps {
            if let app = running.first(where: { entry.bundleIDs.contains($0.bundleIdentifier ?? "") }) {
                found.append(RightKitHotkeyHolder(name: app.localizedName ?? entry.name, source: "running"))
            }
        }
        found += systemHolders(of: combo, systemShortcuts: systemShortcuts)
        return found
    }

    /// The launchers and macOS shortcuts that answer a Space key out of the box.
    @MainActor
    public static func launcherHolders(of combo: RightKitHotkeyCombo) -> [RightKitHotkeyHolder] {
        holders(of: combo, knownApps: launchers.filter { $0.combo == combo }.map(\.app), systemShortcuts: spaceShortcuts)
    }

    private static let launchers: [(app: RightKitHotkeyKnownApp, combo: RightKitHotkeyCombo)] = {
        let option = RightKitHotkeyCombo(keyCode: UInt32(kVK_Space), modifiers: .option)
        let command = RightKitHotkeyCombo(keyCode: UInt32(kVK_Space), modifiers: .command)
        return [
            (RightKitHotkeyKnownApp(name: "ChatGPT", bundleIDs: ["com.openai.chat", "com.openai.codex"]), option),
            (RightKitHotkeyKnownApp(name: "Raycast", bundleIDs: ["com.raycast.macos"]), option),
            (RightKitHotkeyKnownApp(name: "Alfred", bundleIDs: ["com.runningwithcrayons.Alfred"]), option),
            (RightKitHotkeyKnownApp(name: "LaunchBar", bundleIDs: ["at.obdev.LaunchBar"]), command),
        ]
    }()

    private static let spaceShortcuts = [
        RightKitSymbolicHotkey(id: "60", name: "macOS (previous input source)"),
        RightKitSymbolicHotkey(id: "61", name: "macOS (next input source)"),
        RightKitSymbolicHotkey(id: "64", name: "macOS (Spotlight)"),
        RightKitSymbolicHotkey(id: "65", name: "macOS (Finder search)"),
    ]

    private static func systemHolders(
        of combo: RightKitHotkeyCombo, systemShortcuts: [RightKitSymbolicHotkey]
    ) -> [RightKitHotkeyHolder] {
        guard let table = CFPreferencesCopyAppValue("AppleSymbolicHotKeys" as CFString,
                                                    "com.apple.symbolichotkeys" as CFString) as? [String: Any]
        else { return [] }
        let mask = CGEventFlags([.maskAlternate, .maskCommand, .maskControl, .maskShift]).rawValue
        var out: [RightKitHotkeyHolder] = []
        for shortcut in systemShortcuts {
            guard let entry = table[shortcut.id] as? [String: Any],
                  (entry["enabled"] as? Bool) == true,
                  let value = entry["value"] as? [String: Any],
                  let parameters = value["parameters"] as? [Any], parameters.count >= 3,
                  let keyCode = (parameters[1] as? NSNumber)?.intValue,
                  let modifiers = (parameters[2] as? NSNumber)?.uint64Value
            else { continue }
            if keyCode == Int(combo.keyCode), modifiers & mask == combo.modifiers.cgEventFlags.rawValue & mask {
                out.append(RightKitHotkeyHolder(name: shortcut.name, source: "system"))
            }
        }
        return out
    }
}

/// One chord taken at the hardware tap, ahead of whichever app registered it.
public final class RightKitChordTap: @unchecked Sendable {
    private static var modifiers: CGEventFlags { [.maskAlternate, .maskCommand, .maskControl, .maskShift] }

    private let stopQueue: DispatchQueue
    private let onNotice: @Sendable (RightKitEventTapNotice) -> Void
    private let willPress: @Sendable () -> Void
    private var hub: RightKitWatchedEventTap?
    private var token: RightKitEventTapToken?
    private var combo: RightKitHotkeyCombo?
    private let lock = NSLock()
    private var chordDown = false

    /// `willPress` runs on the tap's thread as the chord goes down, before `onPress` reaches the main queue.
    public init(
        onNotice: @escaping @Sendable (RightKitEventTapNotice) -> Void = { _ in },
        willPress: @escaping @Sendable () -> Void = {}
    ) {
        self.willPress = willPress
        stopQueue = DispatchQueue(label: "rightkit.chord-tap-stop", qos: .utility)
        self.onNotice = onNotice
    }

    public var isRunning: Bool { hub?.isRunning == true }

    public var runningCombo: RightKitHotkeyCombo? { isRunning ? combo : nil }

    private func clearChord() {
        lock.lock()
        chordDown = false
        lock.unlock()
    }

    private func finishChord() -> Bool {
        lock.lock()
        let was = chordDown
        chordDown = false
        lock.unlock()
        return was
    }

    private func register(on hub: RightKitWatchedEventTap, _ combo: RightKitHotkeyCombo,
                          onPress: @escaping @MainActor @Sendable () -> Void) -> RightKitEventTapToken {
        let keyCode = Int64(combo.keyCode)
        let wanted = combo.modifiers.cgEventFlags
        return hub.register(priority: 100) { [weak self] type, event in
            guard let self else { return .pass }
            let flags = event.flags.intersection(Self.modifiers)
            if type == .flagsChanged {
                if flags != wanted { self.clearChord() }
                return .pass
            }
            guard event.getIntegerValueField(.keyboardEventKeycode) == keyCode else { return .pass }
            if type == .keyUp {
                return self.finishChord() ? .swallow : .pass
            }
            guard type == .keyDown else { return .pass }
            guard flags == wanted else {
                self.clearChord()
                return .pass
            }
            self.lock.lock()
            self.chordDown = true
            self.lock.unlock()
            if event.getIntegerValueField(.keyboardEventAutorepeat) == 0 {
                self.willPress()
                DispatchQueue.main.async { onPress() }
            }
            return .swallow
        }
    }

    public func start(_ combo: RightKitHotkeyCombo, onPress: @escaping @MainActor @Sendable () -> Void) -> Bool {
        if let hub, hub.isRunning {
            if let token { hub.unregister(token) }
            token = register(on: hub, combo, onPress: onPress)
            self.combo = combo
            clearChord()
            return true
        }
        let fresh = RightKitWatchedEventTap(
            location: .cghidEventTap, events: [.keyDown, .keyUp, .flagsChanged], onNotice: onNotice)
        let made = register(on: fresh, combo, onPress: onPress)
        guard fresh.start() else {
            fresh.unregister(made)
            return false
        }
        hub = fresh
        token = made
        self.combo = combo
        clearChord()
        return true
    }

    public func stop() {
        let old = hub
        if let old, let token { old.unregister(token) }
        hub = nil
        token = nil
        combo = nil
        clearChord()
        if let old { stopQueue.async { old.stop() } }
    }
}

/// A chord tap that needs Accessibility and keeps trying: after a failure it retries when the app
/// becomes active or the Accessibility setting changes. It asks for Accessibility once.
@MainActor
public final class RightKitPriorityChord {
    public enum Failure: Equatable, Sendable {
        case needsAccessibility
        case inputMonitoringDenied
        case tapRefused
    }

    public enum Outcome: Equatable, Sendable {
        case alreadyRunning
        case started
        case failed(Failure)
    }

    private let tap: RightKitChordTap
    private var wanted: RightKitHotkeyCombo?
    private var observers: [(center: NotificationCenter, token: NSObjectProtocol)] = []
    private var asked = false

    public var onPress: (@MainActor () -> Void)?
    /// The permission may have changed while the wanted chord is not running; call `start` again.
    public var onRetry: (@MainActor (RightKitHotkeyCombo) -> Void)?

    public init(
        onNotice: @escaping @Sendable (RightKitEventTapNotice) -> Void = { _ in },
        willPress: @escaping @Sendable () -> Void = {}
    ) {
        tap = RightKitChordTap(onNotice: onNotice, willPress: willPress)
    }

    public var isRunning: Bool { tap.isRunning }

    public func start(_ combo: RightKitHotkeyCombo) -> Outcome {
        wanted = combo
        if tap.runningCombo == combo { return .alreadyRunning }
        let trusted = RightKitAXTrust.isTrusted()
        if trusted, tap.start(combo, onPress: { [weak self] in self?.onPress?() }) {
            stopWatching()
            return .started
        }
        let failure: Failure
        if !trusted {
            failure = .needsAccessibility
            if !asked {
                asked = true
                _ = RightKitAXTrust.isTrusted(prompt: true)
            }
        } else {
            failure = CGPreflightListenEventAccess() ? .tapRefused : .inputMonitoringDenied
        }
        watch()
        return .failed(failure)
    }

    public func stop() {
        tap.stop()
        wanted = nil
        stopWatching()
    }

    private func watch() {
        guard observers.isEmpty else { return }
        let retry: @Sendable (Notification) -> Void = { [weak self] _ in
            MainActor.assumeIsolated { self?.retry() }
        }
        let local = NotificationCenter.default
        observers.append((local, local.addObserver(
            forName: NSApplication.didBecomeActiveNotification, object: nil, queue: .main, using: retry)))
        let distributed = DistributedNotificationCenter.default()
        observers.append((distributed, distributed.addObserver(
            forName: Notification.Name("com.apple.accessibility.api"), object: nil, queue: .main, using: retry)))
    }

    private func stopWatching() {
        for entry in observers { entry.center.removeObserver(entry.token) }
        observers.removeAll()
    }

    private func retry() {
        guard let wanted, !tap.isRunning, RightKitAXTrust.isTrusted() else { return }
        onRetry?(wanted)
    }
}
#endif
