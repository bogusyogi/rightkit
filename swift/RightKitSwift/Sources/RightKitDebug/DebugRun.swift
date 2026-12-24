#if DEBUG
import Combine
import Foundation

/// The state of a developer harness run shown on screen.
@MainActor
public final class DebugRun: ObservableObject {
    @Published public private(set) var lines: [String]
    @Published public private(set) var reportPath = ""
    @Published public private(set) var didFail = false

    public var latest: String { lines.last ?? "" }

    public init(starting line: String) {
        lines = [line]
    }

    /// Adds each status line the work sends, then the report's path and `done`.
    public func report(_ work: (@escaping @Sendable (String) -> Void) async throws -> URL) async {
        do {
            let url = try await work { line in
                Task { @MainActor [weak self] in self?.lines.append(line) }
            }
            reportPath = url.path
            lines.append("done")
        } catch {
            fail(error)
        }
    }

    /// Adds `done: <summary>` when the work finishes.
    public func summarize(_ work: () async throws -> String) async {
        do {
            let summary = try await work()
            lines.append("done: \(summary)")
        } catch {
            fail(error)
        }
    }

    private func fail(_ error: any Error) {
        didFail = true
        lines.append("error: \(error.localizedDescription)")
    }
}
#endif
