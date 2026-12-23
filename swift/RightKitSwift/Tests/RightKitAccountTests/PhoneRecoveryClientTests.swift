import Foundation
import XCTest
@testable import RightKitAccount

final class PhoneRecoveryClientTests: XCTestCase {
    private func client(token: String?) throws -> PhoneRecoveryClient {
        let url = try XCTUnwrap(URL(string: "https://example.invalid/phone"))
        return PhoneRecoveryClient(requestURL: url, confirmURL: url) { token }
    }

    func testStripsSeparators() {
        XCTAssertEqual(PhoneRecoveryClient.normalise("+1 (555) 010-01.23"), "+15550100123")
    }

    func testRefusesBadInputAndSignedOutBeforeAnyRequest() async throws {
        do {
            _ = try await client(token: "t").requestVerificationCode(for: "5550100")
            XCTFail("expected invalidPhone")
        } catch {
            XCTAssertEqual(error as? PhoneRecoveryClient.Failure, .invalidPhone)
        }
        do {
            _ = try await client(token: nil).confirmVerificationCode("123456", for: "+15550100123")
            XCTFail("expected notSignedIn")
        } catch {
            XCTAssertEqual(error as? PhoneRecoveryClient.Failure, .notSignedIn)
        }
    }
}
