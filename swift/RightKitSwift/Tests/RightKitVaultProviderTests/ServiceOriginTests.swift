import XCTest
@testable import RightKitVaultProvider

// The refusals mirror rightkit-password-vault's `WebOrigin::parse` under the default policy. Each refused input is one the
// vault refuses, or (raw non-ASCII) one this side refuses on purpose.

final class ServiceOriginTests: XCTestCase {
    func testAcceptedOriginsAreNormalised() {
        XCTAssertEqual(ServiceOrigin.normalize("https://Example.com/login?next=/"), "https://example.com")
        XCTAssertEqual(ServiceOrigin.normalize("HTTPS://example.com:443"), "https://example.com")
        XCTAssertEqual(ServiceOrigin.normalize("https://example.com:8443/x#frag"), "https://example.com:8443")
        XCTAssertEqual(ServiceOrigin.normalize("https://example.com."), "https://example.com")
        XCTAssertEqual(ServiceOrigin.normalize("https://a-b.example.co.uk"), "https://a-b.example.co.uk")
    }

    func testWhitespaceControlAndBackslashAreRefused() {
        XCTAssertNil(ServiceOrigin.normalize(" https://example.com"))
        XCTAssertNil(ServiceOrigin.normalize("https://example.com "))
        XCTAssertNil(ServiceOrigin.normalize("https://exa mple.com"))
        XCTAssertNil(ServiceOrigin.normalize("https://example.com\n"))
        XCTAssertNil(ServiceOrigin.normalize("https://example.com\u{0007}"))
        XCTAssertNil(ServiceOrigin.normalize("https://example.com\\evil.example"))
    }

    func testEmptyAndOverlongInputIsRefused() {
        XCTAssertNil(ServiceOrigin.normalize(""))
        XCTAssertNil(ServiceOrigin.normalize("https://"))
        XCTAssertNil(ServiceOrigin.normalize("https:///path"))
        XCTAssertNil(ServiceOrigin.normalize("https://" + String(repeating: "a", count: 2100) + ".example"))
        let labels = Array(repeating: String(repeating: "a", count: 60), count: 5).joined(separator: ".")
        XCTAssertNil(ServiceOrigin.normalize("https://" + labels))
        XCTAssertNil(ServiceOrigin.normalize("https://" + String(repeating: "a", count: 64) + ".example"))
    }

    func testOtherSchemesAndBareHostsAreRefused() {
        XCTAssertNil(ServiceOrigin.normalize("http://example.com"))
        XCTAssertNil(ServiceOrigin.normalize("ftp://example.com"))
        XCTAssertNil(ServiceOrigin.normalize("example.com"))
    }

    func testUserInformationIsRefused() {
        XCTAssertNil(ServiceOrigin.normalize("https://user@example.com"))
        XCTAssertNil(ServiceOrigin.normalize("https://user:secret@example.com"))
    }

    func testIPLiteralsInAnyFormAreRefused() {
        XCTAssertNil(ServiceOrigin.normalize("https://[::1]:443"))
        XCTAssertNil(ServiceOrigin.normalize("https://[2001:db8::1]"))
        XCTAssertNil(ServiceOrigin.normalize("https://127.0.0.1"))
        XCTAssertNil(ServiceOrigin.normalize("https://1.2.3.4"))
        XCTAssertNil(ServiceOrigin.normalize("https://0x7f.0.0.1"))
        XCTAssertNil(ServiceOrigin.normalize("https://2130706433"))
    }

    func testBadPortsAreRefused() {
        XCTAssertNil(ServiceOrigin.normalize("https://example.com:0"))
        XCTAssertNil(ServiceOrigin.normalize("https://example.com:08"))
        XCTAssertNil(ServiceOrigin.normalize("https://example.com:65536"))
        XCTAssertNil(ServiceOrigin.normalize("https://example.com:123456"))
        XCTAssertNil(ServiceOrigin.normalize("https://example.com:"))
        XCTAssertNil(ServiceOrigin.normalize("https://example.com:abc"))
        XCTAssertNil(ServiceOrigin.normalize("https://example.com:-1"))
    }

    func testWildcardsAndMalformedLabelsAreRefused() {
        XCTAssertNil(ServiceOrigin.normalize("https://*.example.com"))
        XCTAssertNil(ServiceOrigin.normalize("https://exa*mple.com"))
        XCTAssertNil(ServiceOrigin.normalize("https://-bad.example.com"))
        XCTAssertNil(ServiceOrigin.normalize("https://bad-.example.com"))
        XCTAssertNil(ServiceOrigin.normalize("https://ab--cd.example.com"))
        XCTAssertNil(ServiceOrigin.normalize("https://example..com"))
        XCTAssertNil(ServiceOrigin.normalize("https://example_site.com"))
        XCTAssertNil(ServiceOrigin.normalize("https://.example.com"))
    }

    func testValidPunycodeLabelsAreAccepted() {
        for label in ["xn--bcher-kva", "xn--mnchen-3ya", "xn--nxasmq6b", "xn--e1afmkfd", "xn--zckzah", "xn--zca"] {
            XCTAssertEqual(ServiceOrigin.normalize("https://\(label).example"), "https://\(label).example", label)
        }
        XCTAssertEqual(ServiceOrigin.normalize("https://XN--BCHER-KVA.example"), "https://xn--bcher-kva.example")
    }

    func testMalformedPunycodeLabelsAreRefused() {
        // Empty payload, digits that run out, overflow.
        for label in ["xn--", "xn--999999999", "xn--zzzzzzzz"] {
            XCTAssertNil(ServiceOrigin.normalize("https://\(label).example"), label)
        }
    }

    func testNonCanonicalOrDisallowedPunycodeLabelsAreRefused() {
        let refused = [
            "xn---tda",        // decodes to U+00FC, whose canonical payload is "tda"
            "xn--wca",         // upper-case U+00DC
            "xn--pple-43d",    // Cyrillic and Latin mixed
            "xn--80ak6aa92e",  // Cyrillic that reads as Latin
            "xn--bc-4eb",      // a letter outside the allow-list
        ]
        for label in refused {
            XCTAssertNil(ServiceOrigin.normalize("https://\(label).example"), label)
        }
    }

    func testRawNonASCIIHostsAreRefusedHere() {
        XCTAssertNil(ServiceOrigin.normalize("https://b\u{00FC}cher.example"))
        XCTAssertNil(ServiceOrigin.normalize("https://xn--bcher-kva.ex\u{00E4}mple"))
    }

    func testIdentifierFromOriginUsesTheSameRules() {
        XCTAssertNil(ServiceIdentifierValue(origin: "https://127.0.0.1"))
        XCTAssertNil(ServiceIdentifierValue(origin: "https://example.com:0"))
        XCTAssertNil(ServiceIdentifierValue(origin: "https://example.com?x=1"))
        XCTAssertNil(ServiceIdentifierValue(origin: "https://example.com#x"))
        XCTAssertEqual(ServiceIdentifierValue(origin: "https://example.com:443"),
                       ServiceIdentifierValue(kind: .domain, identifier: "example.com"))
    }
}
