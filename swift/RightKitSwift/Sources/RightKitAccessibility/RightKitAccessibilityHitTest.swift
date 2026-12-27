import Foundation

#if os(macOS)
import ApplicationServices

extension RightKitAXElement {
    /// The deepest accessibility element at a point in global display coordinates (top-left origin),
    /// across all apps, or nil when nothing is there or Accessibility is not trusted. Pass `timeout`
    /// (seconds) to cap how long a hung app can block the call.
    ///
    /// `timeout` is PROCESS-WIDE: a timeout set on a system-wide element becomes the default for every
    /// AX element in the process, so this changes the bound of every other AX call that has not set
    /// its own. To bound one hit test only, use the instance form on an application element and set
    /// `setMessagingTimeout` on that element.
    public static func element(atPosition point: CGPoint, timeout: Float? = nil) -> RightKitAXElement? {
        let system = systemWide
        if let timeout { system.setMessagingTimeout(timeout) }
        return system.element(atPosition: point)
    }

    /// The deepest accessibility element at a point in global display coordinates (top-left origin)
    /// inside THIS element: an application element made with `application(pid:)` asks that one app,
    /// the system-wide element asks across all apps. nil when nothing is there or Accessibility is not
    /// trusted. Sets no timeout: the bound is whatever the caller gave this element through
    /// `setMessagingTimeout`, so no other element's bound changes.
    ///
    /// Off the main thread, this process's own interface is never returned: AppKit answers for it on the
    /// calling thread, and main-actor view code ends the app there. Over one of this process's windows
    /// the lookup waits for the main thread, so never call this from a queue the main thread waits on.
    public func element(atPosition point: CGPoint) -> RightKitAXElement? {
        if Thread.isMainThread { return hitTest(point) }
        guard Self.ownWindowCovers(point) else { return hitTest(point) }
        let hit = DispatchQueue.main.sync { hitTest(point) }
        return hit?.pid == ProcessInfo.processInfo.processIdentifier ? nil : hit
    }

    private func hitTest(_ point: CGPoint) -> RightKitAXElement? {
        var out: AXUIElement?
        let error = AXUIElementCopyElementAtPosition(raw, Float(point.x), Float(point.y), &out)
        guard error == .success, let out else { return nil }
        return RightKitAXElement(out)
    }

    static func ownWindowCovers(_ point: CGPoint) -> Bool {
        let own = ProcessInfo.processInfo.processIdentifier
        let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
        return windows.contains { window in
            guard (window[kCGWindowOwnerPID as String] as? NSNumber)?.int32Value == own,
                  let bounds = window[kCGWindowBounds as String] as? NSDictionary,
                  let frame = CGRect(dictionaryRepresentation: bounds) else { return false }
            return frame.contains(point)
        }
    }

    /// The part of `window` the app's focused element covers, or nil when Accessibility is not trusted,
    /// the element is smaller than 8 points either way, or it covers more than nine tenths of the window.
    public static func focusedRect(pid: pid_t, within window: CGRect) -> CGRect? {
        guard RightKitAXTrust.isTrusted() else { return nil }
        guard let frame = application(pid: pid).element(kAXFocusedUIElementAttribute)?.frame else { return nil }
        let clamped = frame.intersection(window)
        guard !clamped.isNull, clamped.width >= 8, clamped.height >= 8 else { return nil }
        if clamped.width * clamped.height > window.width * window.height * 0.9 { return nil }
        return clamped
    }
}
#endif
