import Combine
import Foundation

/// One transient message that clears itself. A newer message restarts the clock. `Kind` is the
/// host's (info, warning, ...); the view that draws it is too.
@MainActor
public final class RightKitToast<Kind>: ObservableObject {
    @Published public private(set) var message = ""
    @Published public private(set) var kind: Kind
    private var clearTask: Task<Void, Never>?

    public init(kind: Kind) { self.kind = kind }

    deinit { clearTask?.cancel() }

    public func present(_ message: String, kind: Kind, duration: TimeInterval) {
        clearTask?.cancel()
        self.message = message
        self.kind = kind
        clearTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: UInt64(duration * 1_000_000_000))
            guard !Task.isCancelled, let self, self.message == message else { return }
            self.message = ""
        }
    }

    /// Stops the pending clear; the message stays.
    public func cancel() { clearTask?.cancel() }
}
