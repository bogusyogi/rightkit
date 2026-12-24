#if os(macOS)
import AppKit
import ApplicationServices
import Carbon.HIToolbox
import RightKitAccessibility
import RightKitHotkeys

/// Replaces a typed keyword with its text in the focused field of another app. Feed it key and mouse
/// events from an event tap. It never expands in a password field, under Secure Keyboard Entry, with
/// an input method, or while the host's own window is key, and it puts the clipboard back.
public final class RightKitTextExpander: @unchecked Sendable {
    private static let hardCap = 32
    private static let idleSeconds: TimeInterval = 5
    private static let restoreDelay: TimeInterval = 1.5
    private static let maxSavedBytes = 32 * 1024 * 1024
    private static let transientType = NSPasteboard.PasteboardType("org.nspasteboard.TransientType")
    private static let concealedType = NSPasteboard.PasteboardType("org.nspasteboard.ConcealedType")
    private typealias SavedItem = [(type: NSPasteboard.PasteboardType, data: Data)]

    private static let keyLock = NSLock()
    private static var panelKey = false
    private static var windowKey = false

    /// For a panel of the host's that takes keys without its window becoming key.
    public static func setHostPanelIsKey(_ on: Bool) {
        keyLock.lock(); panelKey = on; keyLock.unlock()
    }

    private static func setWindowKey(_ on: Bool) {
        keyLock.lock(); windowKey = on; keyLock.unlock()
    }

    private static var hostWindowIsKey: Bool {
        keyLock.lock(); defer { keyLock.unlock() }
        return panelKey || windowKey
    }

    /// The text for a typed keyword, or nil to leave it.
    public var resolve: (@MainActor (String) -> String?)?
    /// The saved clipboard was put back; a clipboard history can ignore that write.
    public var didRestorePasteboard: (@MainActor () -> Void)?
    public var didExpand: (@MainActor () -> Void)?

    private let marker: Int64
    private let ownBundlePrefix: String

    private let lock = NSLock()
    private var keywords: [[Character]] = []
    private var cap = 0
    private var active = false
    private var buffer: [Character] = []
    private var boundaryKnown = false
    private var lastKey = Date.distantPast
    private var frontPID: pid_t = 0
    private var generation = 0
    private var idleItem: DispatchWorkItem?
    private var plainLayout = false
    private var observers: [(center: NotificationCenter, token: NSObjectProtocol)] = []

    /// `marker` goes into the source user data of every posted event. Apps whose bundle identifier
    /// starts with `ownBundlePrefix` are the host's and are never typed into.
    public init(marker: Int64, ownBundlePrefix: String) {
        self.marker = marker
        self.ownBundlePrefix = ownBundlePrefix
        let main = OperationQueue.main
        let own = NotificationCenter.default
        observers.append((own, own.addObserver(forName: NSWindow.didBecomeKeyNotification, object: nil, queue: main) { _ in
            Self.setWindowKey(true)
        }))
        observers.append((own, own.addObserver(forName: NSWindow.didResignKeyNotification, object: nil, queue: main) { _ in
            Self.setWindowKey(false)
        }))
        let workspace = NSWorkspace.shared.notificationCenter
        observers.append((workspace, workspace.addObserver(forName: NSWorkspace.didActivateApplicationNotification, object: nil, queue: main) { [weak self] _ in
            self?.clear(boundary: true)
        }))
        let distributed = DistributedNotificationCenter.default()
        observers.append((distributed, distributed.addObserver(
            forName: Notification.Name("com.apple.Carbon.TISNotifySelectedKeyboardInputSourceChanged"),
            object: nil, queue: main) { [weak self] _ in
            self?.refreshInputSource()
        }))
        DispatchQueue.main.async { [weak self] in self?.refreshInputSource() }
    }

    deinit {
        for observer in observers { observer.center.removeObserver(observer.token) }
    }

    private func refreshInputSource() {
        var plain = false
        if let unmanaged = TISCopyCurrentKeyboardInputSource() {
            let source = unmanaged.takeRetainedValue()
            if let raw = TISGetInputSourceProperty(source, kTISPropertyInputSourceType) {
                let kind = Unmanaged<CFString>.fromOpaque(raw).takeUnretainedValue() as String
                plain = kind == "TISTypeKeyboardLayout"
            }
        }
        lock.lock(); plainLayout = plain; lock.unlock()
        if !plain { clear(boundary: false) }
    }

    /// `candidates` are the keywords that may expand. A keyword needs two characters or more and starts
    /// with a sign; one that begins a longer keyword is dropped.
    public func configure(keywords candidates: [String], on: Bool) {
        var found: [[Character]] = []
        if on { found = Self.triggers(candidates) }
        lock.lock()
        if found != keywords || active != (on && !found.isEmpty) {
            keywords = found
            cap = min(Self.hardCap, found.map { $0.count }.max() ?? 0)
            active = on && !found.isEmpty
            clearLocked(boundary: false)
        }
        lock.unlock()
    }

    static func triggers(_ candidates: [String]) -> [[Character]] {
        var found: [[Character]] = []
        for candidate in candidates {
            guard let keyword = triggerKeyword(candidate) else { continue }
            if !found.contains(keyword) { found.append(keyword) }
        }
        return found.filter { keyword in
            !found.contains { $0.count > keyword.count && Array($0.prefix(keyword.count)) == keyword }
        }
    }

    public func reset() {
        lock.lock()
        active = false
        keywords = []
        cap = 0
        clearLocked(boundary: false)
        lock.unlock()
    }

    private static func triggerKeyword(_ raw: String) -> [Character]? {
        let chars = Array(raw)
        guard chars.count >= 2, chars.count <= hardCap, let first = chars.first,
              !first.isLetter, !first.isNumber else { return nil }
        if raw.contains("--") || raw.contains("...") { return nil }
        for char in chars {
            if char.isWhitespace || char.isNewline { return nil }
            if char.unicodeScalars.contains(where: { $0.value < 0x20 || $0.value == 0x7F }) { return nil }
        }
        return chars
    }

    private static func isWord(_ char: Character) -> Bool { char.isLetter || char.isNumber }

    private func clearLocked(boundary: Bool) {
        buffer.removeAll()
        boundaryKnown = boundary
        frontPID = 0
        generation += 1
        idleItem?.cancel()
        idleItem = nil
    }

    private func clear(boundary: Bool) {
        lock.lock(); clearLocked(boundary: boundary); lock.unlock()
    }

    private func armIdleLocked() {
        idleItem?.cancel()
        let item = DispatchWorkItem { [weak self] in self?.clear(boundary: false) }
        idleItem = item
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.idleSeconds, execute: item)
    }

    public func handle(_ type: CGEventType, _ event: CGEvent) -> RightKitTapDecision {
        switch type {
        case .leftMouseDown, .leftMouseUp:
            clear(boundary: true)
            return .pass
        case .keyDown:
            break
        default:
            return .pass
        }
        if event.getIntegerValueField(.eventSourceUserData) == marker { return .pass }

        lock.lock(); let listening = active; let plain = plainLayout; lock.unlock()
        guard listening else { return .pass }

        if event.getIntegerValueField(.eventSourceUnixProcessID) != 0 {
            clear(boundary: false)
            return .pass
        }
        if IsSecureEventInputEnabled() || !RightKitAXTrust.isTrusted() || Self.hostWindowIsKey || !plain {
            clear(boundary: false)
            return .pass
        }
        let notTyping: CGEventFlags = [.maskCommand, .maskControl, .maskAlternate, .maskSecondaryFn]
        if !event.flags.intersection(notTyping).isEmpty {
            clear(boundary: false)
            return .pass
        }
        guard let front = NSWorkspace.shared.frontmostApplication,
              front.processIdentifier != getpid(),
              !(front.bundleIdentifier ?? "").hasPrefix(ownBundlePrefix)
        else {
            clear(boundary: false)
            return .pass
        }
        let pid = front.processIdentifier
        let key = event.getIntegerValueField(.keyboardEventKeycode)
        let text = Self.typedText(event)
        let now = Date()

        var matched: [Character]?
        var expected = 0
        lock.lock()
        if !active {
            lock.unlock()
            return .pass
        }
        if pid != frontPID || now.timeIntervalSince(lastKey) > Self.idleSeconds {
            clearLocked(boundary: false)
        }
        frontPID = pid
        lastKey = now
        generation += 1
        if key == Int64(kVK_Return) || key == Int64(kVK_ANSI_KeypadEnter) || key == Int64(kVK_Tab) {
            clearLocked(boundary: true)
            lock.unlock()
            return .pass
        }
        if key == Int64(kVK_Delete) {
            if buffer.isEmpty { boundaryKnown = false } else { buffer.removeLast() }
            if buffer.isEmpty { idleItem?.cancel(); idleItem = nil } else { armIdleLocked() }
            lock.unlock()
            return .pass
        }
        guard let text else {
            clearLocked(boundary: false)
            lock.unlock()
            return .pass
        }
        for char in text {
            buffer.append(char)
            if buffer.count > cap {
                boundaryKnown = !Self.isWord(buffer.removeFirst())
            }
        }
        for keyword in keywords where keyword.count <= buffer.count {
            guard Array(buffer.suffix(keyword.count)) == keyword else { continue }
            let start = buffer.count - keyword.count
            let boundary = start > 0 ? !Self.isWord(buffer[start - 1]) : boundaryKnown
            if !boundary { continue }
            if let current = matched, current.count >= keyword.count { continue }
            matched = keyword
        }
        if matched != nil {
            clearLocked(boundary: false)
            expected = generation
            frontPID = pid
        } else if buffer.isEmpty {
            idleItem?.cancel(); idleItem = nil
        } else {
            armIdleLocked()
        }
        lock.unlock()

        if let matched {
            let word = String(matched)
            let token = expected
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) { [weak self] in
                MainActor.assumeIsolated { self?.expand(word, generation: token, pid: pid) }
            }
        }
        return .pass
    }

    private static func typedText(_ event: CGEvent) -> String? {
        var length = 0
        var units = [UniChar](repeating: 0, count: 8)
        event.keyboardGetUnicodeString(maxStringLength: units.count, actualStringLength: &length, unicodeString: &units)
        guard length > 0, length <= units.count else { return nil }
        let typed = Array(units.prefix(length))
        for unit in typed where unit < 0x20 || unit == 0x7F || (0xF700...0xF8FF).contains(unit) {
            return nil
        }
        return String(decoding: typed, as: UTF16.self)
    }

    /// The text field the replacement may go into, or nil. `expected` is nil once the keyword has
    /// been deleted: from then on a later key press must not drop the paste, so only the target
    /// (app, secure input, host window, and the field the caller compares) decides.
    @MainActor
    private func replaceableField(generation expected: Int?, pid: pid_t) -> RightKitAXElement? {
        lock.lock()
        let stillValid = expected.map { active && generation == $0 && plainLayout } ?? true
        lock.unlock()
        guard stillValid, !Self.hostWindowIsKey, NSApp.keyWindow == nil,
              !IsSecureEventInputEnabled(), RightKitAXTrust.isTrusted(),
              NSWorkspace.shared.frontmostApplication?.processIdentifier == pid
        else { return nil }
        return Self.focusedTextField(pid: pid)
    }

    @MainActor
    private static func focusedTextField(pid: pid_t) -> RightKitAXElement? {
        let system = RightKitAXElement.systemWide
        system.setMessagingTimeout(0.15)
        guard let focused = system.element("AXFocusedUIElement") else { return nil }
        guard focused.pid == pid else { return nil }
        let role = focused.string("AXRole") ?? ""
        let subrole = focused.string("AXSubrole") ?? ""
        if subrole == "AXSecureTextField" { return nil }
        if ["AXTextField", "AXTextArea", "AXComboBox"].contains(role) || subrole == "AXSearchField" { return focused }
        return (try? focused.value("AXSelectedTextRange")) != nil ? focused : nil
    }

    @MainActor
    private func expand(_ keyword: String, generation expected: Int, pid: pid_t) {
        guard let field = replaceableField(generation: expected, pid: pid),
              let resolver = resolve, let snippet = resolver(keyword), !snippet.isEmpty
        else { return }

        let board = NSPasteboard.general
        guard let saved = Self.snapshot(board) else { return }
        board.clearContents()
        let item = NSPasteboardItem()
        guard item.setString(snippet, forType: .string),
              item.setData(Data(), forType: Self.transientType),
              board.writeObjects([item])
        else {
            restore(saved, ifChangeCount: nil)
            return
        }
        let written = board.changeCount

        post(kVK_Delete, flags: [], count: keyword.count)
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.08) { [weak self] in
            MainActor.assumeIsolated {
                // Tab or a click moves the focus within the same app: never paste into another field.
                guard let self, self.replaceableField(generation: nil, pid: pid) == field else {
                    self?.restore(saved, ifChangeCount: written)
                    return
                }
                self.post(kVK_ANSI_V, flags: .maskCommand, count: 1)
                self.didExpand?()
                DispatchQueue.main.asyncAfter(deadline: .now() + Self.restoreDelay) {
                    MainActor.assumeIsolated { self.restore(saved, ifChangeCount: written) }
                }
            }
        }
    }

    private static func snapshot(_ board: NSPasteboard) -> [SavedItem]? {
        if board.types?.contains(concealedType) == true { return nil }
        var total = 0
        var items: [SavedItem] = []
        for item in board.pasteboardItems ?? [] {
            if item.types.contains(concealedType) { return nil }
            var entry: SavedItem = []
            for type in item.types {
                guard let data = item.data(forType: type) else { return nil }
                total += data.count
                if total > maxSavedBytes { return nil }
                entry.append((type: type, data: data))
            }
            items.append(entry)
        }
        return items
    }

    @MainActor
    private func restore(_ saved: [SavedItem], ifChangeCount written: Int?) {
        let board = NSPasteboard.general
        if let written, board.changeCount != written { return }
        board.clearContents()
        var items: [NSPasteboardItem] = []
        for entry in saved {
            let item = NSPasteboardItem()
            for part in entry { item.setData(part.data, forType: part.type) }
            items.append(item)
        }
        if !items.isEmpty { _ = board.writeObjects(items) }
        didRestorePasteboard?()
    }

    private func post(_ key: Int, flags: CGEventFlags, count: Int) {
        let source = CGEventSource(stateID: .hidSystemState)
        for _ in 0..<max(count, 1) {
            for down in [true, false] {
                guard let event = CGEvent(keyboardEventSource: source, virtualKey: CGKeyCode(key), keyDown: down)
                else { continue }
                event.flags = flags
                event.setIntegerValueField(.eventSourceUserData, value: marker)
                event.post(tap: .cghidEventTap)
            }
        }
    }
}
#endif
