#if os(macOS)
import AppKit

/// The camera housing cut into a display's top edge.
public struct RightKitCameraHousing: Equatable, Sendable {
    public var width: CGFloat
    public var height: CGFloat

    public init(width: CGFloat, height: CGFloat) {
        self.width = width
        self.height = height
    }

    /// From the width of the display, the two areas beside the housing and the safe area's top. Nil
    /// when they leave no housing.
    public init?(displayWidth: CGFloat, left: CGSize, right: CGSize, safeAreaTop: CGFloat) {
        let width = displayWidth - left.width - right.width
        let height = max(safeAreaTop, max(left.height, right.height))
        guard width > 0, height > 0 else { return nil }
        self.init(width: width, height: height)
    }
}

public extension NSScreen {
    /// The display's identity across restarts and replugs.
    var rightKitDisplayUUID: String? {
        let screenNumber = NSDeviceDescriptionKey("NSScreenNumber")
        guard let number = deviceDescription[screenNumber] as? NSNumber,
              let unmanaged = CGDisplayCreateUUIDFromDisplayID(number.uint32Value)
        else { return nil }
        let uuid = unmanaged.takeRetainedValue()
        return CFUUIDCreateString(nil, uuid) as String
    }

    /// Nil on a display with no camera housing.
    var rightKitCameraHousing: RightKitCameraHousing? {
        guard let left = auxiliaryTopLeftArea, let right = auxiliaryTopRightArea else { return nil }
        return RightKitCameraHousing(displayWidth: frame.width, left: left.size, right: right.size,
                                     safeAreaTop: safeAreaInsets.top)
    }
}
#endif
