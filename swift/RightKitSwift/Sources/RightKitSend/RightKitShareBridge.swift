#if os(macOS)
import Foundation

/// The files a share engine and its host talk through: the state the engine publishes and the
/// commands the host leaves for it.
@MainActor
public final class RightKitShareBridge {
    public private(set) var state: RightKitShareState?
    public var onState: ((RightKitShareState) -> Void)?
    /// Runs once, after the first read has been applied.
    public var afterFirstRead: (@MainActor () -> Void)?

    private let stateURL: URL
    private let commandsDirectory: URL
    private let staleAfter: TimeInterval
    private let relaunchAfter: TimeInterval
    private let commandPosted: () -> Void
    private let queue: DispatchQueue
    private var reading = false
    private var readAgain = false
    private var launchedAt = Date.distantPast
    private var supervisor: Timer?

    public init(stateURL: URL, commandsDirectory: URL, queueLabel: String, staleAfter: TimeInterval,
                relaunchAfter: TimeInterval, commandPosted: @escaping () -> Void) {
        self.stateURL = stateURL
        self.commandsDirectory = commandsDirectory
        self.staleAfter = staleAfter
        self.relaunchAfter = relaunchAfter
        self.commandPosted = commandPosted
        self.queue = DispatchQueue(label: queueLabel, qos: .utility)
    }

    /// The state while the engine is still publishing it, nil once it has gone quiet.
    public var live: RightKitShareState? {
        guard let state else { return nil }
        return Date().timeIntervalSince1970 * 1000 - state.updatedAt < staleAfter * 1000 ? state : nil
    }

    public func read() {
        guard !reading else { readAgain = true; return }
        reading = true
        let url = stateURL
        queue.async { [weak self] in
            let decoded = (try? Data(contentsOf: url))
                .flatMap { try? JSONDecoder().decode(RightKitShareState.self, from: $0) }
            DispatchQueue.main.async { [weak self] in
                MainActor.assumeIsolated { self?.apply(decoded) }
            }
        }
    }

    private func apply(_ decoded: RightKitShareState?) {
        reading = false
        if let decoded {
            state = decoded
            onState?(decoded)
        }
        if readAgain {
            readAgain = false
            read()
        } else if let after = afterFirstRead {
            afterFirstRead = nil
            after()
        }
    }

    /// True when the engine is quiet, its app is not running and it is time to start it again.
    public func shouldLaunch(appRunning: @autoclosure () -> Bool) -> Bool {
        if live != nil { return false }
        if appRunning() { return false }
        if Date().timeIntervalSince(launchedAt) < relaunchAfter { return false }
        launchedAt = Date()
        return true
    }

    /// Has `launch` start the engine's app when `shouldLaunch` says so while `wanted`: after the first
    /// read, then every `interval`.
    public func supervise(every interval: TimeInterval, tolerance: TimeInterval, wanted: @escaping @MainActor () -> Bool,
                          appRunning: @escaping @MainActor () -> Bool, launch: @escaping @MainActor () -> Void) {
        let watch: @MainActor () -> Void = { [weak self] in
            guard wanted(), self?.shouldLaunch(appRunning: appRunning()) == true else { return }
            launch()
        }
        afterFirstRead = watch
        supervisor?.invalidate()
        supervisor = Timer.scheduledTimer(withTimeInterval: interval, repeats: true) { _ in
            MainActor.assumeIsolated { watch() }
        }
        supervisor?.tolerance = tolerance
    }

    public func command(_ body: [String: Any]) {
        guard let data = try? JSONSerialization.data(withJSONObject: body) else { return }
        try? FileManager.default.createDirectory(at: commandsDirectory, withIntermediateDirectories: true)
        let stamp = String(format: "%020.0f-%@", Date().timeIntervalSince1970 * 1_000_000, UUID().uuidString)
        let temp = commandsDirectory.appendingPathComponent("\(stamp).tmp")
        let final = commandsDirectory.appendingPathComponent("\(stamp).json")
        do {
            try data.write(to: temp, options: .atomic)
            try FileManager.default.moveItem(at: temp, to: final)
        } catch { return }
        commandPosted()
    }
}
#endif
