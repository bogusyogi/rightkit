#if os(macOS)
import AppKit

/// Lets an app that is not active set the pointer shape, through a private WindowServer property.
@MainActor
enum RightKitBackgroundCursor {
    private typealias DefaultConnection = @convention(c) () -> Int32
    private typealias SetProperty = @convention(c) (Int32, Int32, CFString, CFTypeRef) -> Int32

    private static var enabled = false

    /// Works once per process. `refused` takes the WindowServer status, nil when macOS lacks the call.
    static func enable(refused: (Int?) -> Void) {
        guard !enabled else { return }
        enabled = true
        guard let handle = dlopen(nil, RTLD_NOW),
              let connection = dlsym(handle, "_CGSDefaultConnection"),
              let set = dlsym(handle, "CGSSetConnectionProperty")
        else {
            refused(nil)
            return
        }
        let cid = unsafeBitCast(connection, to: DefaultConnection.self)()
        let status = unsafeBitCast(set, to: SetProperty.self)(
            cid, cid, "SetsCursorInBackground" as CFString, true as NSNumber)
        if status != 0 { refused(Int(status)) }
    }
}

/// The pointer shape of an overlay whose app is not active: at most one on the cursor stack.
@MainActor
public final class RightKitPushedCursor {
    private let refused: (Int?) -> Void
    public private(set) var shown: NSCursor?

    /// `refused` hears once that background shapes do not work: the WindowServer status, or nil when
    /// macOS lacks the call.
    public init(refused: @escaping (Int?) -> Void) { self.refused = refused }

    public func show(_ wanted: NSCursor?) {
        RightKitBackgroundCursor.enable(refused: refused)
        guard wanted !== shown else { return }
        if shown != nil { NSCursor.pop() }
        wanted?.push()
        shown = wanted
    }
}
#endif
