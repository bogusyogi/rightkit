#if canImport(SwiftUI)
import SwiftUI

public extension View {
    /// Shows the view at `size` when a debug build was launched with `flag`; a release build reads nothing.
    @ViewBuilder
    func debugDynamicTypeSize(_ size: DynamicTypeSize, flag: String) -> some View {
        if DebugLaunch.isSet(flag) {
            dynamicTypeSize(size)
        } else {
            self
        }
    }
}
#endif
