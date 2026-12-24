#if os(macOS)
import AppKit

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
    var rightKitHardwareNotch: RightKitHardwareNotch? {
        guard let left = auxiliaryTopLeftArea, let right = auxiliaryTopRightArea else { return nil }
        return RightKitHardwareNotch(displayWidth: frame.width, left: left.size, right: right.size,
                                     safeAreaTop: safeAreaInsets.top)
    }
}
#endif
