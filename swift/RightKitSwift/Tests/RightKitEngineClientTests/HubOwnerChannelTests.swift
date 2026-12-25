#if os(macOS)
import CryptoKit
import XCTest
@testable import RightKitEngineClient

final class HubOwnerChannelTests: XCTestCase {
    private let domain = "test.command.v1"

    private func envelope(_ text: String, counter: UInt64, key: Data, ts: UInt64) -> [String: Any] {
        let message = HubOwnerMessage.bytes(domain: domain, counter: counter, ts: ts, text: text)
        let mac = HMAC<SHA256>.authenticationCode(for: message, using: SymmetricKey(data: key))
        return ["signed": text, "counter": counter, "ts": ts, "mac": mac.map { String(format: "%02x", $0) }.joined()]
    }

    private var now: UInt64 { UInt64(Date().timeIntervalSince1970 * 1000) }

    private func openedChannel() throws -> (HubOwnerHost, Data) {
        var host = HubOwnerHost(domain: domain)
        let pipe = try XCTUnwrap(host.prepare())
        try host.handOver(to: 42)
        let hex = String(decoding: pipe.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
        return (host, try XCTUnwrap(HubOwnerMessage.bytes(hex: hex)))
    }

    func testOpensASignedCommandOnceAndInOrder() throws {
        var (host, key) = try openedChannel()
        XCTAssertEqual(key.count, 32)
        let first = envelope(#"{"command":"quit"}"#, counter: 1, key: key, ts: now)
        XCTAssertEqual(host.open(first)?["command"] as? String, "quit")
        XCTAssertNil(host.open(first))
        XCTAssertNotNil(host.open(envelope("{}", counter: 2, key: key, ts: now)))
    }

    func testRefusesAForgedOrStaleCommandAndAnEndedHub() throws {
        var (host, key) = try openedChannel()
        XCTAssertNil(host.open(envelope("{}", counter: 1, key: Data(count: 32), ts: now)))
        XCTAssertNil(host.open(envelope("{}", counter: 1, key: key, ts: now - 60_001)))
        host.hubExited(pid: 41)
        XCTAssertNotNil(host.open(envelope("{}", counter: 1, key: key, ts: now)))
        host.hubExited(pid: 42)
        XCTAssertNil(host.open(envelope("{}", counter: 2, key: key, ts: now)))
    }

    func testAnAbandonedKeyIsNeverHandedOver() throws {
        var host = HubOwnerHost(domain: domain)
        let pipe = try XCTUnwrap(host.prepare())
        host.abandon()
        XCTAssertFalse(host.holdsPendingKey)
        try host.handOver(to: 42)
        try pipe.fileHandleForWriting.close()
        XCTAssertEqual(pipe.fileHandleForReading.readDataToEndOfFile(), Data())
        XCTAssertFalse(host.holdsKey)
    }

    func testHexNeedsWholePairsOfDigits() {
        XCTAssertEqual(HubOwnerMessage.bytes(hex: "00fF"), Data([0, 255]))
        XCTAssertNil(HubOwnerMessage.bytes(hex: "0"))
        XCTAssertNil(HubOwnerMessage.bytes(hex: "+f"))
    }
}
#endif
