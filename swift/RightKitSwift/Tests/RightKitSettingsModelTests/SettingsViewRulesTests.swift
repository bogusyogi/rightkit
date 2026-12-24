import Foundation
import Testing

@testable import RightKitSettingsModel

struct SettingsViewRulesTests {
    @Test func aWindowIsLiveResetOrMissing() {
        let now = Date(timeIntervalSince1970: 1_000)
        func window(resetsAt: Double) -> SettingsClaudeWindow {
            SettingsClaudeWindow(label: "Session", usedFraction: 1.4, resetsAt: resetsAt)
        }
        let left = SettingsTimeLeft(until: 4_600, now: now)!
        #expect(SettingsWindowReading(window(resetsAt: 4_600), now: now) == .live(left: left, used: 1))
        #expect(SettingsWindowReading(window(resetsAt: 900), now: now) == .reset)
        #expect(SettingsWindowReading(nil, now: now) == .unread)
    }

    @Test func aRowMovesOnlyWithinItsList() {
        #expect(!SettingsGauges.canMove(at: 0, by: -1, count: 3))
        #expect(SettingsGauges.canMove(at: 0, by: 1, count: 3))
        #expect(!SettingsGauges.canMove(at: 2, by: 1, count: 3))
    }

    @Test func onlyAnInactiveAccountWithNoFolderIsForgotten() {
        var account = SettingsClaudeAccount(id: "a", name: "A")
        account.capturedAt = 10
        account.onDisk = false
        #expect(account.canForget)
        #expect(account.cachedAt == 10)
        account.active = true
        #expect(!account.canForget)
        #expect(account.cachedAt == nil)
    }

    @Test func aMissingKeyIsUnpublishedOnlyOnceTheNotchReported() {
        #expect(SettingsKeyGate(published: true, reported: true) == .published)
        #expect(SettingsKeyGate(published: false, reported: true) == .unpublished)
        #expect(SettingsKeyGate(published: false, reported: false) == .unknown)
    }

    @Test func onlyALatchedProcessIsRetried() {
        #expect(SettingsHubProcess("latched: exit 3").canRetry)
        #expect(!SettingsHubProcess("running").canRetry)
    }

    @Test func theChatOverviewPutsAFailureFirst() {
        var chat = SettingsChat()
        chat.enabled = false
        #expect(SettingsChatOverview(chat).status == .off)
        chat.lastError = "no socket"
        #expect(SettingsChatOverview(chat).status == .failed("no socket"))
        chat.lastError = ""
        chat.enabled = true
        chat.localChats = 2
        var activity = SettingsChatActivity()
        activity.sentMs = 5
        chat.activity = activity
        let overview = SettingsChatOverview(chat)
        #expect(overview.status == .on(localChats: 2, links: []))
        #expect(overview.lastSent?.ms == 5)
        #expect(overview.lastSent?.outcome == nil)
    }

    @Test func aTypedNumberIsClampedRevertedOrLeftAlone() {
        let clamped = SettingsRules.wholeCommit("99", published: 5, min: 1, max: 10)
        #expect(clamped.text == "10" && clamped.write == 10)
        let reverted = SettingsRules.wholeCommit("x", published: 5, min: 1, max: 10)
        #expect(reverted.text == "5" && reverted.write == nil)
        #expect(SettingsRules.wholeCommit("5", published: 5, min: 1, max: 10).write == nil)
    }

    @Test func aRefusedShortcutStaysMarkedUntilItIsReplaced() {
        var draft = SettingsShortcutDraft()
        draft.begin("a")
        #expect(draft.save(optionName: "opt", allowCommand: true) == nil)
        #expect(draft.invalid)
        draft.text = "ctrl+option+d"
        #expect(draft.save(optionName: "opt", allowCommand: true) == "ctrl+opt+d")
        #expect(!draft.invalid)
    }
}
