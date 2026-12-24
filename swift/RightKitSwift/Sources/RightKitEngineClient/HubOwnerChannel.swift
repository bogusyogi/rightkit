import Foundation
#if canImport(CryptoKit)
import CryptoKit
#endif
#if os(macOS)
import Security
#endif

/// What both ends of the owner channel sign: domain, counter and time, one line each, then the command.
public enum HubOwnerMessage {
    public static func bytes(domain: String, counter: UInt64, ts: UInt64, text: String) -> Data {
        Data("\(domain)\n\(counter)\n\(ts)\n".utf8) + Data(text.utf8)
    }

    /// The bytes of a hex text; nil unless it is whole pairs of hex digits.
    public static func bytes(hex text: String) -> Data? {
        let digits = text.utf8.compactMap { Character(UnicodeScalar($0)).hexDigitValue }
        guard digits.count == text.utf8.count, digits.count % 2 == 0 else { return nil }
        return Data(stride(from: 0, to: digits.count, by: 2).map { UInt8(digits[$0] << 4 | digits[$0 + 1]) })
    }
}

#if os(macOS)
/// The host's end of the owner channel: a fresh key goes to each spawned hub over its standard input,
/// and only commands signed with that key, in order and recent, are opened.
public struct HubOwnerHost {
    private let domain: String
    private let freshMs: UInt64
    private var pending: (key: Data, pipe: Pipe)?
    private var key: SymmetricKey?
    private var hubPid: pid_t?
    private var counter: UInt64 = 0

    var holdsKey: Bool { key != nil }
    var holdsPendingKey: Bool { pending != nil }

    public init(domain: String, freshMs: UInt64 = 60_000) {
        self.domain = domain
        self.freshMs = freshMs
    }

    /// The standard input for the next hub, which ends the old channel; nil when no key could be made.
    public mutating func prepare() -> Pipe? {
        key = nil
        counter = 0
        pending = nil
        var bytes = [UInt8](repeating: 0, count: 32)
        guard SecRandomCopyBytes(kSecRandomDefault, bytes.count, &bytes) == errSecSuccess else { return nil }
        let pipe = Pipe()
        _ = fcntl(pipe.fileHandleForReading.fileDescriptor, F_SETFD, FD_CLOEXEC)
        _ = fcntl(pipe.fileHandleForWriting.fileDescriptor, F_SETFD, FD_CLOEXEC)
        pending = (Data(bytes), pipe)
        return pipe
    }

    /// Writes the prepared key as hex to the spawned hub. Throws when the hub did not take it.
    public mutating func handOver(to pid: pid_t?) throws {
        hubPid = pid
        guard let (token, pipe) = pending else { return }
        pending = nil
        let writer = pipe.fileHandleForWriting
        defer { try? writer.close() }
        _ = fcntl(writer.fileDescriptor, F_SETNOSIGPIPE, 1)
        try writer.write(contentsOf: Data(token.map { String(format: "%02x", $0) }.joined().utf8))
        key = SymmetricKey(data: token)
    }

    /// Drops a prepared key whose hub never started.
    public mutating func abandon() { pending = nil }

    /// Ends the channel when the exited process is the hub that holds the key.
    public mutating func hubExited(pid: pid_t) {
        if pid == hubPid { key = nil }
    }

    /// The command inside a signed envelope, or nil when it is forged, replayed or stale.
    public mutating func open(_ envelope: [String: Any]) -> [String: Any]? {
        guard let key,
              let text = envelope["signed"] as? String,
              let next = (envelope["counter"] as? NSNumber)?.uint64Value, next > counter,
              let ts = (envelope["ts"] as? NSNumber)?.uint64Value,
              let mac = (envelope["mac"] as? String).flatMap(HubOwnerMessage.bytes(hex:)), mac.count == 32
        else { return nil }
        let now = UInt64(max(0, Date().timeIntervalSince1970 * 1000))
        guard (now > ts ? now - ts : ts - now) < freshMs else { return nil }
        let message = HubOwnerMessage.bytes(domain: domain, counter: next, ts: ts, text: text)
        guard HMAC<SHA256>.isValidAuthenticationCode(mac, authenticating: message, using: key) else { return nil }
        counter = next
        return (try? JSONSerialization.jsonObject(with: Data(text.utf8))) as? [String: Any]
    }
}
#endif
