import Foundation

#if os(macOS)
/// A dragged screen region, saved to a folder and posted to the engine's thread with a question.
@MainActor
public final class RightKitSnip {
    private let folder: () -> URL
    private var running = false

    /// `folder` holds the pictures; it is created when a snip is taken.
    public init(folder: @escaping () -> URL) {
        self.folder = folder
    }

    /// Asks for a region and posts it. A second call while one is open does nothing, and so does a
    /// cancelled drag. `call` sends one engine request; `posted` runs once it has been sent.
    public func capture(question: String, call: @escaping @Sendable (String, Data) async -> Void,
                        posted: @escaping @MainActor () -> Void) {
        guard !running else { return }
        running = true
        let directory = folder()
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let file = directory.appendingPathComponent("snip-\(UUID().uuidString.lowercased()).png")
        Task.detached {
            let taken = RightKitRegionCapture.interactive(to: file)
            if taken, let params = Self.post(question: question, file: file) {
                await call("thread.post", params)
                await posted()
            }
            await self.done()
        }
    }

    private func done() { running = false }

    /// The body of the `thread.post` that carries a snip.
    nonisolated static func post(question: String, file: URL) -> Data? {
        let body: [String: Any] = [
            "text": question,
            "origin": "snip",
            "attachments": [["kind": "image", "path": file.path]],
        ]
        return try? JSONSerialization.data(withJSONObject: body)
    }
}
#endif
