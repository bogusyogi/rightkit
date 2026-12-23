import Foundation

extension DictationSurfaceFailure {
    /// A surface that says why it is unavailable lets a foreground start carry on; any other error
    /// does not. `error` builds the host's error for the reason.
    public static func classify<Reason: RawRepresentable>(
        unavailableReason: String?, fallback: Reason, error: (Reason) -> any Error
    ) -> DictationSurfaceFailure where Reason.RawValue == String {
        guard let unavailableReason else {
            return DictationSurfaceFailure(canDegrade: false, reason: "unexpected", error: error(fallback))
        }
        let reason = Reason(rawValue: unavailableReason) ?? fallback
        return DictationSurfaceFailure(canDegrade: true, reason: String(describing: reason), error: error(reason))
    }

    /// Bringing the app forward only helps a surface refused for not being visible.
    public static func allowsForegroundContinuation(reason: String) -> Bool {
        reason == "visibility"
    }
}
