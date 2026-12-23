import Foundation

#if os(macOS)
import Carbon.HIToolbox

/// The process's Carbon hot keys, kept so they can all be registered again after the Mac comes back
/// (see ``RightKitSystemReturn``). Ids stay valid across a re-registration.
@MainActor
public enum RightKitHotkeyBoard {
    private struct Held {
        let combo: RightKitHotkeyCombo
        let handler: @MainActor (RightKitHotkeyEvent) -> Void
        var registration: UInt32?
    }

    private static let registrar = RightKitHotkeyRegistrar()
    private static var held: [UInt32: Held] = [:]
    private static var nextID: UInt32 = 0

    public static func register(
        _ combo: RightKitHotkeyCombo,
        handler: @escaping @MainActor (RightKitHotkeyEvent) -> Void
    ) throws(RightKitHotkeyError) -> UInt32 {
        let registration = try registrar.register(combo, handler: handler)
        nextID += 1
        held[nextID] = Held(combo: combo, handler: handler, registration: registration)
        return nextID
    }

    public static func unregister(_ id: UInt32) {
        if let registration = held.removeValue(forKey: id)?.registration { registrar.unregister(registration) }
    }

    public static func reregister(onFailure: (OSStatus) -> Void = { _ in }) {
        registrar.unregisterAll()
        for (id, entry) in held.sorted(by: { $0.key < $1.key }) {
            do {
                held[id]?.registration = try registrar.register(entry.combo, handler: entry.handler)
            } catch {
                held[id]?.registration = nil
                onFailure(status(error))
            }
        }
    }

    public nonisolated static func status(_ error: RightKitHotkeyError) -> OSStatus {
        switch error {
        case .alreadyRegistered, .unavailable: return OSStatus(eventHotKeyExistsErr)
        case .carbon(let status): return status
        }
    }
}

/// Board hot keys under the host's own ids: binding an id again replaces it, and only the press is
/// reported.
@MainActor
public final class RightKitKeyedHotkeys {
    private var registered: [UInt32: UInt32] = [:]
    private let willPerform: @MainActor () -> Void

    public init(willPerform: @escaping @MainActor () -> Void) {
        self.willPerform = willPerform
    }

    public func bind(
        id: UInt32, keyCode: UInt32, modifiers: RightKitHotkeyModifiers, _ action: @escaping @MainActor () -> Void
    ) -> OSStatus {
        unbind(id)
        do {
            registered[id] = try RightKitHotkeyBoard.register(
                RightKitHotkeyCombo(keyCode: keyCode, modifiers: modifiers)
            ) { [willPerform] event in
                guard event.phase == .pressed else { return }
                willPerform()
                action()
            }
            return noErr
        } catch {
            return RightKitHotkeyBoard.status(error)
        }
    }

    public func unbind(_ id: UInt32) {
        if let ref = registered.removeValue(forKey: id) { RightKitHotkeyBoard.unregister(ref) }
    }

    public func unbind(from start: UInt32) {
        for id in Array(registered.keys) where id >= start { unbind(id) }
    }
}

/// Why one binding of a ``RightKitHotkeyBindingSet`` is not live. `display` is the key in menu glyphs.
public enum RightKitHotkeyBindingFailure<ID: Hashable & Sendable>: Equatable, Sendable {
    case unreadable(text: String)
    case duplicate(of: ID, display: String)
    case carbon(display: String, status: OSStatus)
    case taken(display: String)
}

/// A group of typed hot keys bound together: empty text is off, and the first of two equal keys wins.
@MainActor
public final class RightKitHotkeyBindingSet<ID: Hashable & Sendable> {
    private let options: RightKitHotkeyText.Options
    private var registered: [UInt32] = []

    public init(options: RightKitHotkeyText.Options) {
        self.options = options
    }

    /// Replaces every binding of this set and returns the ones that could not be made.
    public func bind(
        _ bindings: [(id: ID, text: String)], perform: @escaping @MainActor (ID) -> Void
    ) -> [ID: RightKitHotkeyBindingFailure<ID>] {
        unbindAll()
        var failures: [ID: RightKitHotkeyBindingFailure<ID>] = [:]
        var taken: [String: ID] = [:]
        for (id, text) in bindings where !text.isEmpty {
            guard let shortcut = RightKitHotkeyText.parse(text, options: options) else {
                failures[id] = .unreadable(text: text)
                continue
            }
            if let other = taken[shortcut.canonicalText] {
                failures[id] = .duplicate(of: other, display: shortcut.symbolText)
                continue
            }
            taken[shortcut.canonicalText] = id
            do {
                registered.append(try RightKitHotkeyBoard.register(shortcut.combo) { event in
                    guard event.phase == .pressed else { return }
                    perform(id)
                })
            } catch .carbon(let status) {
                failures[id] = .carbon(display: shortcut.symbolText, status: status)
            } catch {
                failures[id] = .taken(display: shortcut.symbolText)
            }
        }
        return failures
    }

    public func unbindAll() {
        for id in registered { RightKitHotkeyBoard.unregister(id) }
        registered.removeAll()
    }
}

extension RightKitHotkeyText {
    /// The key in macOS menu glyphs, for example the control and option marks followed by an arrow.
    public var symbolText: String {
        let key = canonicalText.split(separator: "+").last.map(String.init) ?? ""
        return combo.modifiers.symbols + Self.keySymbol(key)
    }

    private static func keySymbol(_ key: String) -> String {
        switch key {
        case "left": return "\u{2190}"
        case "right": return "\u{2192}"
        case "up": return "\u{2191}"
        case "down": return "\u{2193}"
        case "return": return "\u{21A9}"
        case "delete": return "\u{232B}"
        case "space": return "Space"
        case "tab": return "\u{21E5}"
        default: return key.uppercased()
        }
    }
}
#endif
