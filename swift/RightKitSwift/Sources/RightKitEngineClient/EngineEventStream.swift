import Foundation

/// A `events.subscribe` stream that outlives engine restarts. When a subscription fails or ends
/// while the consumer still listens, it waits and subscribes again: the wait starts at one second,
/// doubles to a ten-second cap, and resets on each delivered frame. The engine's `resync` frame
/// (sent after a gap in its log) reaches the consumer as `resyncTopic`, so the host can reload.
public enum EngineEventStream {
    private static let backoffStart = Duration.seconds(1)
    private static let backoffCap = Duration.seconds(10)

    /// Streams the frames for `topics` until the consumer cancels, resubscribing after failures.
    ///
    /// - Parameters:
    ///   - engine: The client whose `subscribe` is used.
    ///   - topics: The topics to subscribe to.
    ///   - resyncTopic: The topic the host gives the engine's `resync` frame, for example `app.resync`.
    public static func resubscribing(
        _ engine: any EngineClient,
        topics: [String],
        resyncTopic: String
    ) -> AsyncStream<EngineEvent> {
        AsyncStream { continuation in
            let task = Task {
                await pump(engine: engine, topics: topics, resyncTopic: resyncTopic, continuation: continuation)
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    private static func pump(
        engine: any EngineClient,
        topics: [String],
        resyncTopic: String,
        continuation: AsyncStream<EngineEvent>.Continuation
    ) async {
        var backoff = backoffStart
        while !Task.isCancelled {
            do {
                for try await event in engine.subscribe(topics) {
                    backoff = backoffStart
                    continuation.yield(event.topic == "resync" ? resync(resyncTopic) : event)
                }
            } catch {
            }
            if Task.isCancelled { return }
            try? await Task.sleep(for: backoff)
            backoff = min(backoff * 2, backoffCap)
        }
    }

    private static func resync(_ topic: String) -> EngineEvent {
        EngineEvent(topic: topic, payload: Data("{}".utf8))
    }
}
