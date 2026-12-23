import Foundation
import XCTest
import RightKitURLPolicy

/// The outbound URL rules that keep a fetch away from credentials, odd ports and private networks.
final class URLPolicyTests: XCTestCase {
    private func url(_ text: String) -> URL {
        URL(string: text)!
    }

    private func assertRefused(
        _ text: String,
        _ expected: URLPolicyViolation,
        policy: URLPolicy = URLPolicy(),
        line: UInt = #line
    ) {
        XCTAssertThrowsError(try policy.validate(url(text)), line: line) { error in
            XCTAssertEqual(error as? URLPolicyViolation, expected, line: line)
        }
    }

    func testPublicHTTPSAddressPasses() throws {
        let target = url("https://example.com/path?q=1")
        XCTAssertEqual(try URLPolicy().validate(target), target)
    }

    func testPlainHTTPIsRefusedByDefault() {
        assertRefused("http://example.com/", .scheme("http"))
    }

    func testPlainHTTPPassesWhenTheSchemeIsAllowed() throws {
        let policy = URLPolicy(allowedSchemes: ["https", "http"])
        XCTAssertNoThrow(try policy.validate(url("http://example.com/")))
    }

    func testEmbeddedCredentialsAreRefused() {
        assertRefused("https://user:pass@example.com/", .embeddedCredentials)
    }

    func testNonDefaultPortIsRefusedUnlessListed() throws {
        assertRefused("https://example.com:8443/", .port(8443))
        let listed = URLPolicy(allowedPorts: [8443])
        XCTAssertNoThrow(try listed.validate(url("https://example.com:8443/")))
        assertRefused("https://example.com:9443/", .port(9443), policy: listed)
    }

    func testDefaultPortPasses() throws {
        XCTAssertNoThrow(try URLPolicy().validate(url("https://example.com:443/")))
    }

    func testLoopbackAndPrivateIPv4LiteralsAreRefused() {
        assertRefused("https://127.0.0.1/", .privateAddress("127.0.0.1"))
        assertRefused("https://10.0.0.5/", .privateAddress("10.0.0.5"))
        assertRefused("https://192.168.1.10/", .privateAddress("192.168.1.10"))
        assertRefused("https://172.16.0.1/", .privateAddress("172.16.0.1"))
        assertRefused("https://169.254.169.254/", .privateAddress("169.254.169.254"))
        assertRefused("https://100.64.0.1/", .privateAddress("100.64.0.1"))
        assertRefused("https://0.0.0.0/", .privateAddress("0.0.0.0"))
    }

    func testPrivateIPv6AndMappedIPv4LiteralsAreRefused() {
        assertRefused("https://[::1]/", .privateAddress("::1"))
        assertRefused("https://[fe80::1]/", .privateAddress("fe80::1"))
        assertRefused("https://[fc00::1]/", .privateAddress("fc00::1"))
        assertRefused("https://[::ffff:10.0.0.1]/", .privateAddress("::ffff:10.0.0.1"))
    }

    func testLocalNamesAreRefused() {
        assertRefused("https://localhost/", .localName("localhost"))
        assertRefused("https://printer.local/", .localName("printer.local"))
        assertRefused("https://api.internal/", .localName("api.internal"))
        assertRefused("https://intranet/", .localName("intranet"))
    }

    func testPrivateNetworksPassWhenExplicitlyAllowed() throws {
        let policy = URLPolicy(allowPrivateNetworks: true)
        XCTAssertNoThrow(try policy.validate(url("https://10.0.0.5/")))
        XCTAssertNoThrow(try policy.validate(url("https://localhost/")))
    }

    func testAddressesJustOutsidePrivateRangesPass() throws {
        XCTAssertNoThrow(try URLPolicy().validate(url("https://172.32.0.1/")))
        XCTAssertNoThrow(try URLPolicy().validate(url("https://100.63.0.1/")))
        XCTAssertNoThrow(try URLPolicy().validate(url("https://8.8.8.8/")))
    }

    func testIsPrivateAddressClassifiesLiterals() {
        XCTAssertTrue(URLPolicy.isPrivateAddress("172.31.255.255"))
        XCTAssertTrue(URLPolicy.isPrivateAddress("198.18.0.1"))
        XCTAssertTrue(URLPolicy.isPrivateAddress("224.0.0.1"))
        XCTAssertFalse(URLPolicy.isPrivateAddress("8.8.8.8"))
        XCTAssertFalse(URLPolicy.isPrivateAddress("2606:4700:4700::1111"))
        XCTAssertFalse(URLPolicy.isPrivateAddress("example.com"))
    }
}
