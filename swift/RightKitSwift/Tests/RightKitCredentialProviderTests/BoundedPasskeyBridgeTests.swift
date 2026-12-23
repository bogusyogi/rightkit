#if os(iOS)
import Foundation
import XCTest
@testable import RightKitCredentialProvider

/// The bridge that every passkey request passes through: byte caps on what crosses, one deadline per call, and one
/// call in flight. The Rust core is a stub at the `PasskeyCore` seam; the bridge is the code under test. The module
/// only builds for iOS, so these tests run on an iOS destination.
final class BoundedPasskeyBridgeTests: XCTestCase {
    /// Stands in for the Rust core at its seam: counts calls, optionally waits, and returns a fixed output.
    private actor StubCore: PasskeyCore {
        private let delay: UInt64
        private let attestationBytes: Int
        private(set) var registerCalls = 0

        init(delay: UInt64 = 0, attestationBytes: Int = 4) {
            self.delay = delay
            self.attestationBytes = attestationBytes
        }

        func register(_ input: PasskeyRegistrationInput) async throws -> PasskeyRegistrationOutput {
            registerCalls += 1
            if delay > 0 { try await Task.sleep(nanoseconds: delay) }
            return PasskeyRegistrationOutput(
                credentialID: Data([1, 2]),
                attestationObject: Data(repeating: 0, count: attestationBytes)
            )
        }

        func assert(_ input: PasskeyAssertionInput) async throws -> PasskeyAssertionOutput {
            throw PasskeyCoreError.noCredentials
        }
    }

    private func registration(userName: String = "ada") -> PasskeyRegistrationInput {
        PasskeyRegistrationInput(
            relyingPartyID: "example.com",
            userName: userName,
            userHandle: Data([1]),
            clientDataHash: Data(repeating: 0, count: 32),
            requireUserVerification: true
        )
    }

    func testRequestOverTheInputCapIsRefusedBeforeTheCoreRuns() async throws {
        let core = StubCore()
        let bridge = BoundedPasskeyBridge(core: core, limits: .init(maxInputBytes: 16))
        do {
            _ = try await bridge.register(registration(userName: String(repeating: "x", count: 64)))
            XCTFail("an oversize request must be refused")
        } catch {
            XCTAssertEqual(error as? PasskeyCoreError, .refused("request too large"))
        }
        let calls = await core.registerCalls
        XCTAssertEqual(calls, 0)
    }

    func testResponseOverTheOutputCapIsRefused() async throws {
        let core = StubCore(attestationBytes: 70_000)
        let bridge = BoundedPasskeyBridge(core: core)
        do {
            _ = try await bridge.register(registration())
            XCTFail("an oversize response must be refused")
        } catch {
            XCTAssertEqual(error as? PasskeyCoreError, .refused("response too large"))
        }
    }

    func testResponseWithinTheCapsReturnsTheCoreOutput() async throws {
        let bridge = BoundedPasskeyBridge(core: StubCore())
        let output = try await bridge.register(registration())
        XCTAssertEqual(output.credentialID, Data([1, 2]))
        XCTAssertEqual(output.attestationObject.count, 4)
    }

    func testCallPastTheDeadlineTimesOut() async throws {
        let core = StubCore(delay: 5_000_000_000)
        let bridge = BoundedPasskeyBridge(core: core, limits: .init(deadline: 0.1))
        do {
            _ = try await bridge.register(registration())
            XCTFail("a call past its deadline must fail")
        } catch {
            XCTAssertEqual(error as? PasskeyCoreError, .timedOut)
        }
    }

    func testSlotIsReleasedAfterATimeout() async throws {
        let core = StubCore(delay: 5_000_000_000)
        let bridge = BoundedPasskeyBridge(core: core, limits: .init(deadline: 0.1))
        for _ in 0..<2 {
            do {
                _ = try await bridge.register(registration())
                XCTFail("a call past its deadline must fail")
            } catch {
                XCTAssertEqual(error as? PasskeyCoreError, .timedOut)
            }
        }
    }

    func testSecondRequestWhileOneIsInFlightIsRefusedNotQueued() async throws {
        let core = StubCore(delay: 2_000_000_000)
        let bridge = BoundedPasskeyBridge(core: core)
        let input = registration()
        let first = Task { try await bridge.register(input) }
        while await core.registerCalls == 0 {
            try await Task.sleep(nanoseconds: 5_000_000)
        }
        do {
            _ = try await bridge.register(registration())
            XCTFail("a second request in flight must be refused")
        } catch {
            XCTAssertEqual(error as? PasskeyCoreError, .refused("another passkey request is in flight"))
        }
        first.cancel()
        _ = try? await first.value
    }
}
#endif
