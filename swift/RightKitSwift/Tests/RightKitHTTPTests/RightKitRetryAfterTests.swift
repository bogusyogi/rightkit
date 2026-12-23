import Foundation
import Testing
@testable import RightKitHTTP

@Test func retryAfterReadsSecondsAndDates() {
    let now = Date(timeIntervalSince1970: 0)
    #expect(RightKitRetryAfter.seconds(" 90 ", now: now) == 90)
    #expect(RightKitRetryAfter.seconds("-5", now: now) == 0)
    #expect(RightKitRetryAfter.seconds("Thu, 01 Jan 1970 00:02:00 GMT", now: now) == 120)
    #expect(RightKitRetryAfter.seconds("soon", now: now) == nil)
    #expect(RightKitRetryAfter.seconds(nil, now: now) == nil)
}

@Test func backoffDoublesBetweenFloorAndCeiling() {
    #expect(RightKitRetryAfter.backoff(attempt: 0, retryAfter: nil) == 60)
    #expect(RightKitRetryAfter.backoff(attempt: 2, retryAfter: nil) == 240)
    #expect(RightKitRetryAfter.backoff(attempt: 9, retryAfter: nil) == 900)
    #expect(RightKitRetryAfter.backoff(attempt: 0, retryAfter: 300) == 300)
    #expect(RightKitRetryAfter.backoff(attempt: 0, retryAfter: 5000) == 900)
}
