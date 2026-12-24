import Foundation
import RightKitEngineClient
import RightKitHub
import RightKitPresentation
import SwiftUI
import Testing

@testable import RightKitSettingsModel

struct SettingsRulesTests {
    @Test func aListIsWrittenInTheFormItWasPublished() {
        let text = SettingsListValue(.string("[\"a\",\"b\"]"))
        #expect(text.removing(at: 0) == SettingsRules.encodeList(["b"], asText: true))
        let array = SettingsListValue(.array([.string("com.a")]))
        #expect(array.adding("c") == SettingsRules.encodeList(["com.a", "c"], asText: false))
        #expect(array.addingNew("COM.A", caseInsensitive: true) == nil)
        #expect(array.addingNew("COM.A") != nil)
        #expect(SettingsListValue(nil).items.isEmpty)
    }

    @Test func fieldsWriteOnlyWhatChanged() {
        #expect(SettingsRules.changed(" a ", from: "a") == nil)
        #expect(SettingsRules.changed("", from: "a") == "")
        #expect(SettingsRules.typedEntry("  ") == nil)
        #expect(SettingsRules.typedWhole("99", min: 1, max: 10) == 10)
        #expect(SettingsRules.typedWhole("x", min: 1, max: 10) == nil)
        #expect(SettingsRules.slid(0.504, from: 0.5) == nil)
        #expect(SettingsRules.slid(0.516, from: 0.5) == 0.52)
        #expect(!SettingsRules.canStep(1, by: -1, min: 1, max: 2))
        #expect(SettingsRules.canStep(1, by: 1, min: 1, max: 2))
    }

    @Test func resetTimesRoundToMinutes() {
        let now = Date(timeIntervalSince1970: 0)
        #expect(SettingsTimeLeft(until: 0, now: now) == nil)
        #expect(SettingsTimeLeft(until: 5, now: now)?.minutes == 1)
        let left = SettingsTimeLeft(until: 90_060, now: now)
        #expect([left?.days, left?.hours, left?.minutes] == [1, 1, 1])
    }

    @Test func processDetailsStayAsSent() {
        #expect(SettingsHubProcess("latched: exit 3") == .latched(" exit 3"))
        #expect(SettingsHubProcess("odd") == .other("odd"))
        #expect(SettingsEngineTrouble("paused:x") == .paused("x"))
        #expect(SettingsEngineTrouble("running") == nil)
        #expect(SettingsHelperStatus("requiresApproval").isOn)
    }

    @Test func aSearchKeepsPinnedRowsAndAlertsOfShownRows() {
        var rows = SettingsRowList()
        rows.add(id: "pin", pinned: true, EmptyView())
        rows.add(id: "a", text: "Volume", EmptyView())
        rows.foot(id: "a.alert", alert: true, EmptyView())
        rows.foot(id: "a.note", EmptyView())
        rows.add(id: "b", text: "Theme", EmptyView())
        rows.foot(id: "b.alert", alert: true, EmptyView())
        var cards = SettingsCardList()
        cards.add("Sound", rows.rows)
        cards.add("Empty", [])
        func ids(_ words: [String]) -> [[String]] {
            SettingsSearchRules.shown(cards.cards, page: "General", words: words).map { $0.rows.map(\.id) }
        }
        #expect(ids([]).first?.count == 6)
        #expect(ids(["volume"]) == [["pin", "a", "a.alert"]])
        #expect(ids(["missing"]).isEmpty)
    }

    @Test func aLauncherDraftIgnoresARowThatIsGone() {
        var draft = SettingsLauncherDraft("{}")
        #expect(!draft.isDirty)
        draft[\.commands, 0, \.name] = "x"
        #expect(!draft.isDirty)
        draft.config.commands.append(SettingsLauncherConfig.Command())
        draft[\.commands, 0, \.name] = "x"
        #expect(draft[\.commands, 0, \.name] == "x")
        #expect(draft.canSave)
        draft.remove(0, from: \.commands)
        draft.remove(0, from: \.commands)
        #expect(!draft.isDirty)
    }

    @Test func aSavedFormTakesItsSecretsAlong() {
        var form = SecureBoxForm(.login)
        form.label = "Shop"
        form.password = "p"
        form.pin = "1"
        let typed = form.takeSecrets()
        #expect(typed.password == "p" && typed.pin == "1")
        #expect(form.password.isEmpty && form.pin.isEmpty && form.label == "Shop" && form.kind == .login)
    }

    @Test @MainActor func aPinFieldIsEmptiedBeforeAnythingIsSent() {
        let box = SecureBoxModel(engine: SilentEngine(), ownerCommand: { data, _ in data }, wording: blankWording)
        var pin = "1234"
        box.confirmPin(SecureBoxModel.PinAsk(key: "k", value: .bool(true), problem: nil), pin: &pin)
        #expect(pin.isEmpty)
    }

    @Test @MainActor func aRowShowsItsOwnAskBeforeAProblem() async {
        let box = SecureBoxModel(engine: SilentEngine(), ownerCommand: { data, _ in data }, wording: blankWording)
        _ = await box.setCap("cap", text: "x")
        #expect(box.notice(for: "cap", editing: true) == .problem("cap?"))
        #expect(box.notice(for: "cap", editing: false) == nil)
        #expect(box.notice(for: "cap", editing: nil) == .problem("cap?"))
        box.ownerCheckMode = "pin"
        await box.set("a", .bool(true))
        #expect(box.notice(for: "a", editing: nil) == .pin(SecureBoxModel.PinAsk(key: "a", value: .bool(true), problem: nil)))
        #expect(box.notice(for: "b", editing: nil) == nil)
    }

    @Test func permissionButtonsFollowTheStatusShown() {
        let disk = SettingsPermissionState.reported("granted")
        #expect(!disk.canRequest)
        #expect(SettingsPermissionState.restartNeeded.canRequest)
        #expect(SettingsAccountRules.usageTone(0.6, warn: 0.6, problem: 0.85) == .warning)
        #expect(SettingsAccountRules.usageTone(0.85, warn: 0.6, problem: 0.85) == .problem)
        #expect(SettingsAccountRules.usageTone(0.59, warn: 0.6, problem: 0.85) == .ok)
    }

    @Test func nearbyDevicesShowOnlyWhileSharingRuns() {
        let running = SettingsShareState(running: true)
        #expect(SettingsNearbyRules.showsDevices(enabled: nil, share: running))
        #expect(!SettingsNearbyRules.showsDevices(enabled: .bool(false), share: running))
        #expect(!SettingsNearbyRules.showsDevices(enabled: .bool(true), share: nil))
    }

    @Test func aCatalogKeepsDefaultsUntilTheNotchPublishes() {
        let context = SettingsCatalogContext(state: nil, defaults: ["edge": ["left"]], toolWheelKey: "wheel")
        #expect(context.hasToolWheel)
        let follow = HubChoice(value: "follow", title: "F")
        #expect(context.choices("edge", displayKey: "display", follow: follow) { $0 }.map(\.value) == ["left"])
        #expect(context.choices("display", displayKey: "display", follow: follow) { $0 } == [follow])
    }
}

private let blankWording = SecureBoxWording(
    loginNeedsLabel: "", loginNeedsCredentials: "", pinNeeded: "", otpNeedsCode: "", cardNeedsLabel: "",
    cardNotVirtual: "", limitsInvalid: "", autoAboveMax: "", zipInvalid: "", expiryInvalid: "",
    cardNeedsDetails: "", capInvalid: "cap?", loginSaved: "", cardSaved: "", otpSaved: "",
    cancelledWords: "", unavailableWords: "", refusedWords: "", touchIdOnlyRetry: "", removed: { $0 })

/// An engine that answers nothing.
private struct SilentEngine: EngineClient {
    func call(_ method: String, params: Data, timeout: Duration?, onEvent: (@Sendable (Data) -> Void)?) async throws -> Data {
        throw CancellationError()
    }
    func subscribe(_ topics: [String]) -> AsyncThrowingStream<EngineEvent, Error> {
        AsyncThrowingStream { $0.finish() }
    }
    var lifecycle: AsyncStream<EngineLifecycle> { AsyncStream { $0.finish() } }
}
