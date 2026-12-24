#if DEBUG && canImport(ActivityKit) && os(iOS)
@preconcurrency import ActivityKit
import Foundation

/// A Live Activity a design gallery puts on the real system surfaces.
public enum DebugActivityPreview {
    /// For `startFlag` or `endFlag`: runs `cleanup`, ends the preview activities an earlier launch left
    /// (ids starting `idPrefix`), then for `startFlag` requests a new one. True when one was started.
    @MainActor
    public static func run<Attributes: ActivityAttributes>(
        startFlag: String,
        endFlag: String,
        idPrefix: String,
        id: KeyPath<Attributes, String>,
        attributes: (String) -> Attributes,
        state: () -> Attributes.ContentState,
        staleAfter: TimeInterval = 180,
        after cleanup: () async -> Void
    ) async throws -> Bool {
        let start = DebugLaunch.isSet(startFlag)
        guard start || DebugLaunch.isSet(endFlag) else { return false }
        await cleanup()
        for activity in Activity<Attributes>.activities
            where activity.attributes[keyPath: id].hasPrefix(idPrefix) {
            await activity.end(nil, dismissalPolicy: .immediate)
        }
        guard start else { return false }
        _ = try Activity.request(
            attributes: attributes(idPrefix + UUID().uuidString),
            content: ActivityContent(state: state(), staleDate: Date().addingTimeInterval(staleAfter)),
            pushType: nil)
        return true
    }
}
#endif
