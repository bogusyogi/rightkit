import Foundation
import RightKitEngineClient
import RightKitHub
import Testing

@testable import RightKitSettingsModel

/// Answers from a table. While `hold` is set a call waits for it to finish, so a test can look at a busy model.
private final class ScriptedEngine: EngineClient, @unchecked Sendable {
    var replies: [String: String] = [:]
    var hold: AsyncStream<Void>?
    /// Methods that fail, with the engine's error code.
    var failures: [String: String] = [:]
    private(set) var sent: [(method: String, params: Data)] = []

    func call(
        _ method: String, params: Data, timeout: Duration?, onEvent: (@Sendable (Data) -> Void)?
    ) async throws -> Data {
        if let hold { for await _ in hold {} }
        sent.append((method, params))
        if let code = failures[method] { throw EngineError(code: code, message: code, retryable: false) }
        return Data((replies[method] ?? "{}").utf8)
    }

    func subscribe(_ topics: [String]) -> AsyncThrowingStream<EngineEvent, Error> {
        AsyncThrowingStream { $0.finish() }
    }

    var lifecycle: AsyncStream<EngineLifecycle> { AsyncStream { $0.finish() } }
}

@MainActor
private final class Drafts {
    var dropped = 0
}

private struct StateNotch: HubNotchBridge {
    let json: String

    func state() async -> Data? { Data(json.utf8) }
    func command(_ json: Data) async throws {}
    func stateUpdates() -> AsyncStream<Data> { AsyncStream { $0.finish() } }
    func ownerCommand(_ json: Data, timeout: Duration) async throws -> Data { Data() }
}

private struct EmptyStore: HubSettingsStore {
    func get(_ keys: [String]) async throws -> [String: HubSettingValue] { [:] }
    func set(_ key: String, _ value: HubSettingValue) async throws {}
    func observe() -> AsyncStream<[String]> { AsyncStream { $0.finish() } }
}

private let noWords = SecureBoxWording(
    loginNeedsLabel: "", loginNeedsCredentials: "", pinNeeded: "", otpNeedsCode: "", cardNeedsLabel: "",
    cardNotVirtual: "", limitsInvalid: "", autoAboveMax: "", zipInvalid: "", expiryInvalid: "",
    cardNeedsDetails: "", capInvalid: "", loginSaved: "", cardSaved: "", otpSaved: "",
    cancelledWords: "", unavailableWords: "", refusedWords: "", touchIdOnlyRetry: "", removed: { $0 })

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

    @Test @MainActor func clearingNeedsAPickAndAnIdleModel() async {
        let engine = ScriptedEngine()
        let model = SettingsPermissionsModel(engine: engine)
        #expect(!model.foundNothing)
        #expect(!model.canClear)
        engine.replies["tcc_stale_scan"] = "[]"
        await model.scan()
        #expect(model.foundNothing)
        #expect(!model.canClear)
        engine.replies["tcc_stale_scan"] =
            #"[{"id":"com.a","kind":"bundle","services":[{"service":"s","label":"S"}]}]"#
        await model.scan()
        #expect(!model.foundNothing)
        #expect(model.canClear)

        let (hold, release) = AsyncStream<Void>.makeStream()
        engine.hold = hold
        let running = Task { await model.scan() }
        while !model.busy { await Task.yield() }
        #expect(!model.canClear)
        release.finish()
        await running.value
        #expect(model.canClear)
    }

    @Test func onlyTheSignedInAccountOfAFolderIsMarked() {
        let account = SettingsClaudeScan.Account(account: "a", name: "A", chats: 0)
        #expect(SettingsClaudeScan.Root(dir: "d", signedIn: "a", accounts: [account]).isSignedIn(account))
        #expect(!SettingsClaudeScan.Root(dir: "d", signedIn: "b", accounts: [account]).isSignedIn(account))
        #expect(!SettingsClaudeScan.Root(dir: "d", accounts: [account]).isSignedIn(account))
    }

    @Test func theSearchTextHoldsTheNameSummaryFreshnessAndListedAccounts() {
        var account = SettingsAccount(id: "c", name: "Claude")
        account.signInExplanation = "sign in"
        #expect(account.searchText(freshness: "now") == "Claude sign in now ")
        var listed = SettingsClaudeAccount(id: "w", name: "Work")
        listed.email = "a@b.c"
        listed.plan = "max"
        account.summary = "40% used"
        account.claudeAccounts = [listed, SettingsClaudeAccount(id: "h", name: "Home")]
        #expect(account.searchText(freshness: "now") == "Claude 40% used now Work a@b.c max Home  ")
    }

    @Test @MainActor func aRowShowsOnlyWithWhatItNeedsPublished() async {
        let engine = ScriptedEngine()
        let state = """
            {"permissions":[],"permissionErrors":{},"conveniences":{},"version":"","displays":[],"accounts":[],
             "gauges":[],"providerOrder":[],"launcherStatus":null,"clipboardStatus":null,"clipboardCount":0,
             "clipboardBytes":0,"helper":"","helperError":null,"updates":{},"hubProcess":"","engineService":"",
             "settings":{"text":"x","count":3},"options":{"offered":["a"],"empty":[]}}
            """
        let model = SettingsNotchPageModel<Int, Int>(
            kind: 0, role: .other, notch: StateNotch(json: state),
            kit: HubSettingsModel(store: EmptyStore(), groups: []),
            share: SettingsShareModel(engine: engine, events: { _ in AsyncStream { $0.finish() } }),
            permissions: SettingsPermissionsModel(engine: engine),
            secureBox: SecureBoxModel(engine: engine, ownerCommand: { data, _ in data }, wording: noWords),
            claudeMove: SettingsClaudeMoveModel(engine: engine, describeMove: { _, _ in "" }),
            context: { _ in 0 }, lookup: { _ in [:] })
        await model.refreshState()
        #expect(model.publishes("text", .value))
        #expect(!model.publishes("text", .number))
        #expect(model.publishes("count", .number))
        #expect(model.publishes("offered", .options))
        #expect(!model.publishes("empty", .options))
        #expect(!model.publishes("missing", .value))
    }

    @Test @MainActor func aTypedSecureNumberKeepsItsDraftUntilItIsAccepted() async throws {
        let engine = ScriptedEngine()
        engine.replies["remote.settings.challenge"] = #"{"needed":false}"#
        let box = SecureBoxModel(engine: engine, ownerCommand: { data, _ in data }, wording: noWords)
        let drafts = Drafts()
        let drop: @MainActor () -> Void = { drafts.dropped += 1 }

        let nothing = box.saveNumber("k", text: "x", limits: 1...10, dropDraft: drop)
        #expect(nothing == nil)
        #expect(drafts.dropped == 1)
        #expect(engine.sent.isEmpty)

        let save = box.saveNumber("k", text: "99", limits: 1...10, dropDraft: drop)
        #expect(drafts.dropped == 1)
        await save?.value
        #expect(drafts.dropped == 2)
        let written = try #require(engine.sent.last)
        #expect(written.method == "remote.settings.set")
        let body = try #require(try JSONSerialization.jsonObject(with: written.params) as? [String: Any])
        #expect(body["value"] as? Int == 10)

        engine.failures["remote.settings.set"] = "refused"
        await box.saveNumber("k", text: "3", limits: 1...10, dropDraft: drop)?.value
        #expect(drafts.dropped == 2)

        box.ownerCheckMode = "pin"
        await box.saveNumber("k", text: "3", limits: 1...10, dropDraft: drop)?.value
        #expect(box.pinAsk?.key == "k")
        #expect(drafts.dropped == 2)
    }
}
