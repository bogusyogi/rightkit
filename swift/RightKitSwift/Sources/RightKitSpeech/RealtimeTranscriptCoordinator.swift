#if !os(watchOS) // RightKitSpeech is iOS/macOS; the watch recorder is RightKitAudio
import Foundation

/// The partial and final transcript of the session being recorded.
public final class RealtimeTranscriptCoordinator {
    public init() {}

    public struct State: Equatable {
        public let sessionID: String
        public let partialText: String
        public let updatedAt: Date
        public let isFinal: Bool
    }

    private let lock = NSLock()
    private var state: State?

    public func start(sessionID: String) {
        lock.lock()
        state = State(sessionID: sessionID, partialText: "", updatedAt: Date(), isFinal: false)
        lock.unlock()
    }

    public func publish(partialText: String, sessionID: String) {
        lock.lock()
        guard state?.sessionID == sessionID else {
            lock.unlock()
            return
        }
        state = State(
            sessionID: sessionID,
            partialText: partialText,
            updatedAt: Date(),
            isFinal: false
        )
        lock.unlock()
    }

    public func finish(sessionID: String, finalText: String) {
        lock.lock()
        guard state?.sessionID == sessionID else {
            lock.unlock()
            return
        }
        state = State(sessionID: sessionID, partialText: finalText, updatedAt: Date(), isFinal: true)
        lock.unlock()
    }

    public func cancel(sessionID: String) {
        lock.lock()
        if state?.sessionID == sessionID { state = nil }
        lock.unlock()
    }

    public var current: State? {
        lock.lock(); defer { lock.unlock() }
        return state
    }
}
#endif
