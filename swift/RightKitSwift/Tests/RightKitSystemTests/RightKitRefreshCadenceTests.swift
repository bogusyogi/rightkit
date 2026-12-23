import Foundation
import Testing
@testable import RightKitSystem

@Test func refreshWaitsForTheIntervalOfTheCurrentState() {
    #expect(RightKitRefreshCadence.shouldRefresh(isBusy: false, sinceLastAttempt: 300, idleInterval: 300))
    #expect(!RightKitRefreshCadence.shouldRefresh(isBusy: false, sinceLastAttempt: 299, idleInterval: 300))
    #expect(RightKitRefreshCadence.shouldRefresh(isBusy: true, sinceLastAttempt: 30, idleInterval: 300, busyInterval: 30))
    #expect(RightKitRefreshCadence.shouldRefresh(isBusy: false, sinceLastAttempt: 0, idleInterval: 300, resetDue: true))
}

@Test func rollOverCountsOnlyResetsSinceTheLastAttempt() {
    let last = Date(timeIntervalSince1970: 100)
    let now = Date(timeIntervalSince1970: 200)
    #expect(RightKitRefreshCadence.hasRolledOver([Date(timeIntervalSince1970: 150)], since: last, at: now))
    #expect(!RightKitRefreshCadence.hasRolledOver([Date(timeIntervalSince1970: 50), Date(timeIntervalSince1970: 250)], since: last, at: now))
    #expect(!RightKitRefreshCadence.hasRolledOver([Date(timeIntervalSince1970: 150)], since: nil, at: now))
}
