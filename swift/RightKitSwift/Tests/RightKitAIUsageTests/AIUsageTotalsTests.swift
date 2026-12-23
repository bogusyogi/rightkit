import Foundation
import XCTest
import RightKitAIUsage

/// The counts and sums a user reads off a usage reading: expired credits leave the total, grants add up only while
/// active, spend converts from minor units, and an overflowing count is refused. Fixed dates and JSON only.
final class AIUsageTotalsTests: XCTestCase {
    private let now = ISO8601DateFormatter().date(from: "2026-12-24T00:00:00Z")!

    private func date(_ text: String) -> Date {
        ISO8601DateFormatter().date(from: text)!
    }

    private func decodeClaudeCredits(_ json: String) throws -> ClaudeResetCredits {
        try ClaudeUsageResponse.decoder.decode(ClaudeResetCredits.self, from: Data(json.utf8))
    }

    func testExpiredCreditsLeaveTheAvailableCount() {
        let credits = UsageResetCredits(availableCount: 3, credits: [
            .init(id: "expired", status: "available", expiresAt: date("2026-12-23T00:00:00Z"), count: 2),
            .init(id: "live", status: "available", expiresAt: date("2026-12-31T00:00:00Z"), count: 1),
        ])
        let left = credits.unexpired(at: now)
        XCTAssertEqual(left.availableCount, 1)
        XCTAssertFalse(left.credits.contains { $0.id == "expired" })
        XCTAssertTrue(left.credits.contains { $0.id == "live" })
    }

    func testExpiredCountNeverTakesTheTotalBelowZero() {
        let credits = UsageResetCredits(availableCount: 1, credits: [
            .init(id: "old", status: "available", expiresAt: date("2026-12-01T00:00:00Z"), count: 5),
        ])
        XCTAssertEqual(credits.unexpired(at: now).availableCount, 0)
    }

    func testNextExpiryIsTheEarliestAvailableCredit() {
        let early = date("2026-12-26T00:00:00Z")
        let credits = UsageResetCredits(availableCount: 2, credits: [
            .init(id: "late", status: "available", expiresAt: date("2027-01-05T00:00:00Z")),
            .init(id: "early", status: "available", expiresAt: early),
            .init(id: "spent", status: "used", expiresAt: date("2026-12-25T00:00:00Z")),
        ])
        XCTAssertEqual(credits.nextExpiry, early)
        XCTAssertEqual(credits.available.map(\.id), ["early", "late"])
    }

    func testClaudeGrantsAddUpOnlyWhileActiveAndUnpaused() throws {
        let reset = try decodeClaudeCredits("""
        {"eligible": true, "grants": [
          {"id": "g1", "resetsLeft": 2, "startsAt": "2026-12-01T00:00:00Z", "endsAt": "2027-01-01T00:00:00Z", "paused": false},
          {"id": "g2", "resetsLeft": 3, "startsAt": "2026-12-01T00:00:00Z", "endsAt": "2026-12-20T00:00:00Z", "paused": false},
          {"id": "g3", "resetsLeft": 4, "startsAt": "2026-12-01T00:00:00Z", "endsAt": "2027-01-01T00:00:00Z", "paused": true},
          {"id": "g4", "resetsLeft": 0, "startsAt": "2026-12-01T00:00:00Z", "endsAt": "2027-01-01T00:00:00Z", "paused": false},
          {"id": "g5", "resetsLeft": 1, "startsAt": "2026-12-30T00:00:00Z", "endsAt": "2027-01-10T00:00:00Z", "paused": false}
        ]}
        """)
        let credits = try XCTUnwrap(reset.credits(at: now))
        XCTAssertEqual(credits.availableCount, 2)
        XCTAssertEqual(credits.credits.map(\.id), ["g1"])
    }

    func testOverflowingGrantTotalIsRefusedNotWrapped() throws {
        let reset = try decodeClaudeCredits("""
        {"eligible": true, "grants": [
          {"id": "huge", "resetsLeft": 9223372036854775807, "startsAt": "2026-12-01T00:00:00Z", "endsAt": "2027-01-01T00:00:00Z", "paused": false},
          {"id": "one", "resetsLeft": 1, "startsAt": "2026-12-01T00:00:00Z", "endsAt": "2027-01-01T00:00:00Z", "paused": false}
        ]}
        """)
        XCTAssertNil(reset.credits(at: now))
    }

    func testSurfaceIneligibleAccountShowsNoCredits() throws {
        let reset = try decodeClaudeCredits(#"{"eligible": false, "ineligibleReason": "surface", "grants": []}"#)
        XCTAssertNil(reset.credits(at: now))
    }

    func testIneligibleAccountCountsNothing() throws {
        let reset = try decodeClaudeCredits("""
        {"eligible": false, "ineligibleReason": "plan", "grants": [
          {"id": "g1", "resetsLeft": 2, "startsAt": "2026-12-01T00:00:00Z", "endsAt": "2027-01-01T00:00:00Z", "paused": false}
        ]}
        """)
        let credits = try XCTUnwrap(reset.credits(at: now))
        XCTAssertEqual(credits.availableCount, 0)
        XCTAssertTrue(credits.credits.isEmpty)
    }

    func testSpendConvertsMinorUnitsAndSubtractsCleanly() throws {
        let response = try ClaudeUsageResponse.decoder.decode(ClaudeUsageResponse.self, from: Data("""
        {"spend": {"enabled": true,
          "used": {"amount_minor": 1234, "currency": "USD", "exponent": 2},
          "limit": {"amount_minor": 5000, "currency": "USD", "exponent": 2}}}
        """.utf8))
        let used = try XCTUnwrap(response.spend?.used?.value)
        let limit = try XCTUnwrap(response.spend?.limit?.value)
        XCTAssertEqual(used, 12.34, accuracy: 0.000_001)
        XCTAssertEqual(limit - used, 37.66, accuracy: 0.000_001)
    }

    func testSpendWithoutExponentUsesCents() throws {
        let response = try ClaudeUsageResponse.decoder.decode(ClaudeUsageResponse.self, from: Data("""
        {"spend": {"enabled": true, "used": {"amount_minor": 500, "currency": "USD"}}}
        """.utf8))
        let used = try XCTUnwrap(response.spend?.used?.value)
        XCTAssertEqual(used, 5.0, accuracy: 0.000_001)
    }

    func testCodexCountsAvailableCreditsWhenTheServerGivesNoCount() throws {
        let credits = try CodexUsagePayload.resetCredits(from: Data("""
        {"credits": [
          {"id": "late", "status": "available", "expires_at": "2027-01-05T00:00:00Z"},
          {"id": "spent", "status": "redeemed", "expires_at": "2026-12-26T00:00:00Z"},
          {"id": "early", "status": "available", "expires_at": "2026-12-26T00:00:00Z"}
        ]}
        """.utf8))
        XCTAssertEqual(credits.availableCount, 2)
        XCTAssertEqual(credits.available.map(\.id), ["early", "late"])
    }

    func testCodexUsesTheServerCountWhenItGivesOne() throws {
        let credits = try CodexUsagePayload.resetCredits(from: Data("""
        {"available_count": 7, "credits": [{"id": "a", "status": "available"}]}
        """.utf8))
        XCTAssertEqual(credits.availableCount, 7)
    }

    func testCodexRefusesAReplyThatIsNotJSON() {
        XCTAssertThrowsError(try CodexUsagePayload.resetCredits(from: Data("<html>".utf8)))
    }
}
