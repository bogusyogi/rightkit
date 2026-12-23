import Foundation
import RightKitLicense
import XCTest
@testable import RightKitAccount

final class PhoneRecoveryClientTests: XCTestCase {
    private func client(token: String?) throws -> PhoneRecoveryClient {
        let url = try XCTUnwrap(URL(string: "https://example.invalid/phone"))
        return PhoneRecoveryClient(requestURL: url, confirmURL: url) { token }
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

    func testRetryWaitRoundsUpToWholeMinutes() {
        func minutes(_ seconds: Int?) -> Int? {
            PhoneRecoveryClient.Failure.rateLimited(retryAfterSeconds: seconds).retryAfterMinutes
        }
        XCTAssertEqual([0, 60, 61].map(minutes), [1, 1, 2])
        XCTAssertNil(minutes(nil))
        XCTAssertNil(PhoneRecoveryClient.Failure.unavailable.retryAfterMinutes)
    }

    func testEndpointsFollowTheBaseURL() async throws {
        actor Recorder: ContinuityBridgeTransport {
            var paths: [String] = []
            func send(_ request: URLRequest) async throws -> (Data, URLResponse) {
                paths.append(request.url?.path ?? "")
                throw URLError(.notConnectedToInternet)
            }
        }
        let recorder = Recorder()
        let base = try XCTUnwrap(URL(string: "https://example.invalid"))
        let client = PhoneRecoveryClient(baseURL: base, transport: recorder) { "t" }
        _ = try? await client.requestVerificationCode(for: "+15550100123")
        _ = try? await client.confirmVerificationCode("123456", for: "+15550100123")
        let paths = await recorder.paths
        XCTAssertEqual(paths, [
            "/v1/shop/account/recovery/phone/request", "/v1/shop/account/recovery/phone/confirm",
        ])
    }
}
