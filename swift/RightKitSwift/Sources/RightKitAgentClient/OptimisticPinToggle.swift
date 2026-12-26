#if !os(watchOS)
import Foundation
import Observation

/// Flips a pin at once and puts it back when the change fails. One change runs at a time.
@MainActor
@Observable
public final class OptimisticPinToggle {
    public private(set) var errorMessage: String?
    public private(set) var isUpdating = false

    public init() {}

    public func toggle(
        _ messageId: String, from previous: Bool, set: @escaping @MainActor (Bool) -> Void,
        onToggle: @escaping @MainActor (String, Bool) async throws -> Void
    ) {
        guard !isUpdating else { return }
        let next = !previous
        set(next)
        errorMessage = nil
        isUpdating = true
        Task { @MainActor in
            defer { isUpdating = false }
            do {
                try await onToggle(messageId, next)
            } catch {
                set(previous)
                errorMessage = (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
            }
        }
    }
}
#endif
