#if os(macOS)
import AppKit
import RightKitEngineClient
import RightKitSystem

/// Takes the engine's requests to move items that need administrator rights, asks the owner about each
/// and reports what was moved. Runs only while the helper that does the move is enabled.
@MainActor
public final class ElevatedMoveFlow {
    public struct Request: Equatable, Sendable {
        let id: Int
        /// The app the items belong to, or empty.
        public let app: String
        public let paths: [String]

        init?(_ reply: [String: Any]) {
            guard let request = reply["request"] as? [String: Any],
                  let id = (request["id"] as? NSNumber)?.intValue,
                  let paths = request["paths"] as? [String], !paths.isEmpty
            else { return nil }
            self.id = id
            self.paths = paths
            app = request["app"] as? String ?? ""
        }
    }

    private static let helperRecheck: TimeInterval = 60

    private let engine: HostEngineLink
    private let helperEnabled: @MainActor () -> Bool
    private let confirm: @MainActor (Request) -> Bool
    private let move: @Sendable ([String]) async -> [String]?
    private let loop: RightKitPollLoop
    private var helperChecked = RightKitTimedValue<Bool>()
    /// The answer the engine has not taken yet.
    private var unreported: (request: Request, body: Data)?

    /// `move` returns the paths that were moved, or nil when no answer came.
    public init(
        engine: HostEngineLink, interval: TimeInterval = 3, tolerance: TimeInterval = 1,
        helperEnabled: @escaping @MainActor () -> Bool, confirm: @escaping @MainActor (Request) -> Bool,
        move: @escaping @Sendable ([String]) async -> [String]?
    ) {
        self.engine = engine
        self.helperEnabled = helperEnabled
        self.confirm = confirm
        self.move = move
        loop = RightKitPollLoop(every: interval, tolerance: tolerance)
    }

    public func start() {
        guard !loop.isRunning else { return }
        loop.start { [weak self] in self?.probe() }
        probe()
    }

    public func stop() {
        loop.stop()
        helperChecked.forget()
    }

    private func probe() {
        guard !loop.isBusy, engine.isAvailable,
              helperChecked.value(lifetime: Self.helperRecheck, { helperEnabled() }) else { return }
        loop.run { [weak self] in await self?.serve() }
    }

    /// With no answer, what is reported as moved is what is no longer where it was, never a guess
    /// that nothing moved.
    nonisolated static func gone(_ paths: [String]) -> [String] {
        paths.filter { path in
            var info = stat()
            return lstat(path, &info) != 0 && errno == ENOENT
        }
    }

    /// What the engine is told about request `id`; `moved` is the helper's answer. With none
    /// (`nil`, after a timeout or a lost connection) `stillRunning` is true: the helper may still be
    /// moving, so a path that is still in place may yet go.
    nonisolated static func report(id: Int, paths: [String], approved: Bool, moved: [String]?) -> [String: Any] {
        let done: [String] = approved ? moved ?? gone(paths) : []
        var body: [String: Any] = ["id": id, "moved": done, "declined": !approved]
        if approved, moved == nil { body["stillRunning"] = true }
        return body
    }

    private func serve() async {
        await serve(
            next: { [engine] in await engine.reply("apps.elevate.next").flatMap(Request.init) },
            complete: { [engine] body in _ = try await engine.call("apps.elevate.complete", params: body) })
    }

    /// An answer the engine did not take is kept, so the same request is only reported again, never
    /// asked about again.
    func serve(
        next: @MainActor () async -> Request?, complete: @MainActor (Data) async throws -> Void
    ) async {
        while let request = await next() {
            if unreported?.request != request {
                let approved = confirm(request)
                var moved: [String]?
                if approved { moved = await move(request.paths) }
                let body = Self.report(id: request.id, paths: request.paths, approved: approved, moved: moved)
                guard let data = try? JSONSerialization.data(withJSONObject: body) else { return }
                unreported = (request, data)
            }
            guard let body = unreported?.body else { return }
            do { try await complete(body) } catch { return }
            unreported = nil
        }
    }
}

extension NSAlert {
    /// Runs the alert in front of other apps; after `seconds` without an answer it ends as aborted.
    public func runModal(abortingAfter seconds: TimeInterval) -> NSApplication.ModalResponse {
        let timeout = Timer(timeInterval: seconds, repeats: false) { _ in
            MainActor.assumeIsolated { NSApp.abortModal() }
        }
        RunLoop.main.add(timeout, forMode: .common)
        defer { timeout.invalidate() }
        NSApp.activate(ignoringOtherApps: true)
        return runModal()
    }
}
#endif
