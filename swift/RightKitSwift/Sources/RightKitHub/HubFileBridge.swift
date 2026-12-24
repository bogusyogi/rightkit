import Foundation
import RightKitEngineClient
#if canImport(Darwin)
import Darwin
import notify
#endif
#if canImport(CryptoKit)
import CryptoKit
#endif

/// A hub's channel to the process that draws the notch: its published state and its commands.
public protocol HubNotchBridge: Sendable {
    func state() async -> Data?
    func command(_ json: Data) async throws
    func stateUpdates() -> AsyncStream<Data>
    func ownerCommand(_ json: Data, timeout: Duration) async throws -> Data
}

/// The names the two processes agree on. The host passes its own.
public struct HubFileBridgeNames: Sendable {
    public var stateFile: String
    public var commandsDirectory: String
    public var resultsDirectory: String
    public var commandNotification: String
    public var signatureDomain: String

    public init(
        stateFile: String, commandsDirectory: String, resultsDirectory: String,
        commandNotification: String, signatureDomain: String
    ) {
        self.stateFile = stateFile
        self.commandsDirectory = commandsDirectory
        self.resultsDirectory = resultsDirectory
        self.commandNotification = commandNotification
        self.signatureDomain = signatureDomain
    }
}

public struct HubFileBridgeWording: Sendable {
    public var noOwnerChannel: String
    public var noAnswer: String
    public var cannotSign: String
    public var invalidCommand: String

    public init(noOwnerChannel: String, noAnswer: String, cannotSign: String, invalidCommand: String) {
        self.noOwnerChannel = noOwnerChannel
        self.noAnswer = noAnswer
        self.cannotSign = cannotSign
        self.invalidCommand = invalidCommand
    }
}

/// A notch bridge over files in one directory, with signed commands.
public final class HubFileBridge: HubNotchBridge, Sendable {
    public let directory: URL
    private let names: HubFileBridgeNames
    private let wording: HubFileBridgeWording
    private let pollInterval: Duration
    private let owner: OwnerChannel?

    public init(
        directory: URL, names: HubFileBridgeNames, wording: HubFileBridgeWording,
        pollInterval: Duration = .seconds(1), ownerKey: Data? = nil
    ) {
        self.directory = directory
        self.names = names
        self.wording = wording
        self.pollInterval = pollInterval
        self.owner = ownerKey.flatMap {
            $0.count == 32
                ? OwnerChannel(key: $0, domain: names.signatureDomain, cannotSign: wording.cannotSign) : nil
        }
    }

    public static func ownerKeyFromPipe(
        arguments: [String] = CommandLine.arguments, flag: String = "--owner-pipe"
    ) -> Data? {
        guard arguments.contains(flag) else { return nil }
        let bytes = FileHandle.standardInput.readData(ofLength: 64)
        guard bytes.count == 64, let text = String(data: bytes, encoding: .utf8), text.count == 64,
              text.allSatisfy({ $0.isASCII && $0.isHexDigit }) else { return nil }
        var key = Data(capacity: 32)
        var index = text.startIndex
        while index < text.endIndex {
            let next = text.index(index, offsetBy: 2)
            guard let byte = UInt8(text[index..<next], radix: 16) else { return nil }
            key.append(byte)
            index = next
        }
        return key.count == 32 ? key : nil
    }

    #if !os(Windows)
    public static func accountHomePath() -> String {
        if let entry = getpwuid(getuid()), let dir = entry.pointee.pw_dir {
            return String(cString: dir)
        }
        return NSHomeDirectory()
    }
    #endif

    /// `<local app data or Application Support>/<vendor>/<app>`. `appRoot` may resolve the macOS
    /// folder from Application Support; when it returns nil the plain path is used.
    public static func dataDirectory(
        vendor: String, app: String,
        environment: [String: String] = ProcessInfo.processInfo.environment,
        appRoot: (URL) -> URL? = { _ in nil }
    ) -> URL {
        #if os(Windows)
        let base = environment["LOCALAPPDATA"].map { URL(fileURLWithPath: $0, isDirectory: true) }
            ?? URL(fileURLWithPath: environment["USERPROFILE"] ?? NSHomeDirectory(), isDirectory: true)
                .appendingPathComponent("AppData", isDirectory: true)
                .appendingPathComponent("Local", isDirectory: true)
        return base.appendingPathComponent(vendor, isDirectory: true)
            .appendingPathComponent(app, isDirectory: true)
        #else
        let home = accountHomePath()
        let support = URL(fileURLWithPath: home, isDirectory: true)
            .appendingPathComponent("Library", isDirectory: true)
            .appendingPathComponent("Application Support", isDirectory: true)
        if let root = appRoot(support) {
            return root
        }
        return support.appendingPathComponent(vendor, isDirectory: true)
            .appendingPathComponent(app, isDirectory: true)
        #endif
    }

    private var stateURL: URL { directory.appendingPathComponent(names.stateFile) }
    private var commandsURL: URL { directory.appendingPathComponent(names.commandsDirectory, isDirectory: true) }

    /// The refusal of a command that needs the owner channel; also for a bridge that has none.
    public static func ownerChannelRequired(_ message: String) -> EngineError {
        EngineError(code: "owner_channel_required", message: message, retryable: false)
    }

    public func state() async -> Data? {
        Self.readState(stateURL)
    }

    public func command(_ json: Data) async throws {
        _ = try deliver(json)
    }

    private func deliver(_ json: Data) throws -> UInt64 {
        guard let owner else {
            throw Self.ownerChannelRequired(wording.noOwnerChannel)
        }
        guard (try? JSONSerialization.jsonObject(with: json)) as? [String: Any] != nil,
              let text = String(data: json, encoding: .utf8)
        else {
            throw EngineError(code: "invalid_command", message: wording.invalidCommand, retryable: false)
        }
        return try owner.deliver(text: text) { stamp, envelope in try self.place(envelope, stamp: stamp) }
    }

    public func ownerCommand(_ json: Data, timeout: Duration) async throws -> Data {
        let stamp = try deliver(json)
        let result = commandsURL
            .appendingPathComponent(names.resultsDirectory, isDirectory: true)
            .appendingPathComponent("\(stamp).json")
        let deadline = ContinuousClock.now + timeout
        while ContinuousClock.now < deadline {
            if let data = try? Data(contentsOf: result) {
                try? FileManager.default.removeItem(at: result)
                return data
            }
            try await Task.sleep(for: .milliseconds(100))
        }
        throw EngineError(code: "owner_check_timeout", message: wording.noAnswer, retryable: true)
    }

    private func place(_ json: Data, stamp: UInt64) throws {
        let fileManager = FileManager.default
        do {
            try fileManager.createDirectory(at: commandsURL, withIntermediateDirectories: true)
            let finalURL = commandsURL.appendingPathComponent("\(stamp).json")
            let temporaryURL = commandsURL.appendingPathComponent(".\(stamp).tmp")
            try json.write(to: temporaryURL)
            do {
                try fileManager.moveItem(at: temporaryURL, to: finalURL)
            } catch {
                try? fileManager.removeItem(at: temporaryURL)
                throw error
            }
        } catch {
            throw EngineError(code: "command_failed", message: "\(error.localizedDescription)", retryable: true)
        }
        #if canImport(Darwin)
        notify_post(names.commandNotification)
        #endif
    }

    public func stateUpdates() -> AsyncStream<Data> {
        let url = stateURL
        let interval = pollInterval
        return AsyncStream<Data> { continuation in
            let task = Task {
                var last = Self.readState(url)
                while !Task.isCancelled {
                    try? await Task.sleep(for: interval)
                    if Task.isCancelled { break }
                    let current = Self.readState(url)
                    if let current, current != last { continuation.yield(current) }
                    last = current
                }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    static func readState(_ url: URL) -> Data? {
        guard let data = try? Data(contentsOf: url),
              (try? JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed])) != nil
        else { return nil }
        return data
    }

    fileprivate static func nanosecondStamp() -> UInt64 {
        #if canImport(Darwin)
        var now = timespec()
        clock_gettime(CLOCK_REALTIME, &now)
        return UInt64(now.tv_sec) &* 1_000_000_000 &+ UInt64(now.tv_nsec)
        #else
        return UInt64(Date().timeIntervalSince1970 * 1_000_000_000)
        #endif
    }
}

private final class OwnerChannel: @unchecked Sendable {
    private let key: Data
    private let domain: String
    private let cannotSign: String
    private let lock = NSLock()
    private var counter: UInt64 = 0
    private var lastStamp: UInt64 = 0

    init(key: Data, domain: String, cannotSign: String) {
        self.key = key
        self.domain = domain
        self.cannotSign = cannotSign
    }

    func deliver(text: String, write: (UInt64, Data) throws -> Void) throws -> UInt64 {
        #if canImport(CryptoKit)
        return try lock.withLock {
            let stamp = max(HubFileBridge.nanosecondStamp(), lastStamp + 1)
            let next = counter + 1
            let ts = UInt64(Date().timeIntervalSince1970 * 1000)
            let message = Data("\(domain)\n\(next)\n\(ts)\n".utf8) + Data(text.utf8)
            let code = HMAC<SHA256>.authenticationCode(for: message, using: SymmetricKey(data: key))
            let mac = code.map { String(format: "%02x", $0) }.joined()
            let envelope: [String: Any] = ["signed": text, "counter": next, "ts": ts, "mac": mac]
            try write(stamp, try JSONSerialization.data(withJSONObject: envelope))
            counter = next
            lastStamp = stamp
            return stamp
        }
        #else
        throw EngineError(
            code: "owner_channel_required", message: cannotSign, retryable: false)
        #endif
    }
}
