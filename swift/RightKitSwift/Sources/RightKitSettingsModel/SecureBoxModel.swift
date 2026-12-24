import Foundation
import Observation
import RightKitEngineClient

/// The words the secure box shows, supplied by the host. The model keeps no product wording.
public struct SecureBoxWording: Sendable {
    public var loginNeedsLabel: String
    public var loginNeedsCredentials: String
    public var pinNeeded: String
    public var otpNeedsCode: String
    public var cardNeedsLabel: String
    public var cardNotVirtual: String
    public var limitsInvalid: String
    public var autoAboveMax: String
    public var zipInvalid: String
    public var expiryInvalid: String
    public var cardNeedsDetails: String
    public var capInvalid: String
    public var loginSaved: String
    public var cardSaved: String
    public var otpSaved: String
    public var cancelledWords: String
    public var unavailableWords: String
    public var refusedWords: String
    public var touchIdOnlyRetry: String
    public var removed: @Sendable (String) -> String

    public init(
        loginNeedsLabel: String, loginNeedsCredentials: String, pinNeeded: String, otpNeedsCode: String,
        cardNeedsLabel: String, cardNotVirtual: String, limitsInvalid: String, autoAboveMax: String,
        zipInvalid: String, expiryInvalid: String, cardNeedsDetails: String, capInvalid: String,
        loginSaved: String, cardSaved: String, otpSaved: String,
        cancelledWords: String, unavailableWords: String, refusedWords: String, touchIdOnlyRetry: String,
        removed: @escaping @Sendable (String) -> String
    ) {
        self.loginNeedsLabel = loginNeedsLabel
        self.loginNeedsCredentials = loginNeedsCredentials
        self.pinNeeded = pinNeeded
        self.otpNeedsCode = otpNeedsCode
        self.cardNeedsLabel = cardNeedsLabel
        self.cardNotVirtual = cardNotVirtual
        self.limitsInvalid = limitsInvalid
        self.autoAboveMax = autoAboveMax
        self.zipInvalid = zipInvalid
        self.expiryInvalid = expiryInvalid
        self.cardNeedsDetails = cardNeedsDetails
        self.capInvalid = capInvalid
        self.loginSaved = loginSaved
        self.cardSaved = cardSaved
        self.otpSaved = otpSaved
        self.cancelledWords = cancelledWords
        self.unavailableWords = unavailableWords
        self.refusedWords = refusedWords
        self.touchIdOnlyRetry = touchIdOnlyRetry
        self.removed = removed
    }
}

@MainActor
@Observable
public final class SecureBoxModel {
    public struct Item: Decodable, Identifiable, Equatable, Sendable {
        public let id: String
        public let kind: String
        public let label: String
        public let host: String?
        public let hosts: [String]?
        public let totp: Bool?
        public let last4: String?
        public let maxCents: Int?
        public let autoCents: Int?
        public let monthCents: Int?
        public let spentCents: Int?
        public let held: Int?
    }

    public struct Listing: Decodable, Sendable {
        public let items: [Item]
        public let spentCents: [String: Int]?
        public let capAutoCents: Int?
        public let capMonthCents: Int?
        public let heldCents: [String: Int]?
        public let unknownCents: [String: Int]?
    }

    public struct PinAsk: Equatable {
        public let key: String
        public let value: SettingsJSON
        public var problem: String?

        public init(key: String, value: SettingsJSON, problem: String?) {
            self.key = key
            self.value = value
            self.problem = problem
        }
    }

    private struct LoginBody: Encodable {
        let kind = "login"
        let label: String
        let host: String
        let username: String
        let password: String
        let pin: String
        var totp: String?
    }

    private struct TotpBody: Encodable {
        let kind = "login"
        let id: String
        let totp: String
        let pin: String
    }

    private struct CardBody: Encodable {
        let kind = "card"
        let label: String
        let hosts: [String]
        let number: String
        let expMonth: Int
        let expYear: Int
        let cvv: String
        let name: String
        let zip: String
        let virtual = true
        let maxCents: Int
        let autoCents: Int
        let monthCents: Int
        let pin: String
    }

    public struct CardEntry {
        public var label = ""
        public var shops = ""
        public var zip = ""
        public var maxDollars = ""
        public var autoDollars = "0"
        public var monthDollars = ""
        public var virtual = false
        public var name = ""
        public var number = ""
        public var expiry = ""
        public var cvv = ""

        public init() {}
    }

    private struct ChallengeReply: Decodable {
        let needed: Bool?
        let kind: String?
        let challenge: String?
        let action: String?
        let client: String?
    }

    private enum OwnerCheck {
        case signed([String: Any])
        case cancelled
        case unavailable
    }

    public private(set) var items: [Item] = []
    public private(set) var spent: [String: Int] = [:]
    public private(set) var unknown: [String: Int] = [:]
    public private(set) var capAuto: Int?
    public private(set) var capMonth: Int?
    public private(set) var problem: String?
    public private(set) var status: String?
    public private(set) var busy = false
    public private(set) var pinAsk: PinAsk?
    public var ownerCheckMode = "both"
    private let engine: any EngineClient
    private let ownerCommand: @Sendable (Data, Duration) async throws -> Data
    private let wording: SecureBoxWording

    /// - Parameter ownerCommand: the owner channel to the notch, which signs an owner challenge.
    public init(
        engine: any EngineClient,
        ownerCommand: @escaping @Sendable (Data, Duration) async throws -> Data,
        wording: SecureBoxWording
    ) {
        self.engine = engine
        self.ownerCommand = ownerCommand
        self.wording = wording
    }

    public func load() async {
        do {
            let listing = try await engine.call("remote.secure.list", EngineEmpty(), as: Listing.self, timeout: .seconds(15))
            items = listing.items
            spent = listing.spentCents ?? [:]
            unknown = listing.unknownCents ?? [:]
            capAuto = listing.capAutoCents
            capMonth = listing.capMonthCents
            problem = nil
        } catch {
            problem = SettingsFormat.describe(error)
        }
    }

    public func remove(_ item: Item) async {
        busy = true
        defer { busy = false }
        do {
            _ = try await engine.call("remote.secure.remove", params: try JSONEncoder().encode(["id": item.id]), timeout: .seconds(15))
            status = wording.removed(item.label)
            problem = nil
            await load()
        } catch {
            problem = SettingsFormat.describe(error)
        }
    }

    public static func cents(_ text: String) -> Int? {
        var t = text.trimmingCharacters(in: .whitespaces)
        if t.hasPrefix("$") { t.removeFirst() }
        let parts = t.split(separator: ".", omittingEmptySubsequences: false)
        guard (1...2).contains(parts.count), parts[0].count >= 1, parts[0].count <= 7,
              parts[0].allSatisfy(\.isASCII), parts[0].allSatisfy(\.isNumber),
              let whole = Int(parts[0]) else { return nil }
        var fraction = 0
        if parts.count == 2 {
            guard parts[1].count >= 1, parts[1].count <= 2, parts[1].allSatisfy(\.isNumber),
                  let f = Int(parts[1]) else { return nil }
            fraction = parts[1].count == 1 ? f * 10 : f
        }
        return whole * 100 + fraction
    }

    public static func expiry(_ text: String) -> (month: Int, year: Int)? {
        let pair = text.trimmingCharacters(in: .whitespaces).split(separator: "/", omittingEmptySubsequences: false)
        guard pair.count == 2,
              let month = Int(pair[0].trimmingCharacters(in: .whitespaces)), (1...12).contains(month) else { return nil }
        let year = pair[1].trimmingCharacters(in: .whitespaces)
        guard year.count == 2 || year.count == 4, let value = Int(year) else { return nil }
        return (month, value)
    }

    public func saveLogin(label: String, host: String, username: String, password: String, totp: String = "", pin: String) async -> Bool {
        guard !label.trimmingCharacters(in: .whitespaces).isEmpty, !host.trimmingCharacters(in: .whitespaces).isEmpty else {
            problem = wording.loginNeedsLabel
            return false
        }
        guard !username.isEmpty, !password.isEmpty else {
            problem = wording.loginNeedsCredentials
            return false
        }
        guard !pin.isEmpty else {
            problem = wording.pinNeeded
            return false
        }
        var body = LoginBody(
            label: label.trimmingCharacters(in: .whitespaces), host: host.trimmingCharacters(in: .whitespaces),
            username: username, password: password, pin: pin)
        if !totp.isEmpty { body.totp = totp.trimmingCharacters(in: .whitespacesAndNewlines) }
        return await put(body, saved: wording.loginSaved)
    }

    public func setTotp(id: String, totp: String, pin: String) async -> Bool {
        let code = totp.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !code.isEmpty else {
            problem = wording.otpNeedsCode
            return false
        }
        guard !pin.isEmpty else {
            problem = wording.pinNeeded
            return false
        }
        return await put(TotpBody(id: id, totp: code, pin: pin), saved: wording.otpSaved)
    }

    public func saveCard(_ card: CardEntry, pin: String) async -> Bool {
        let shops = card.shops.split(whereSeparator: { $0 == "," || $0 == " " || $0 == "\n" }).map(String.init)
        guard !card.label.trimmingCharacters(in: .whitespaces).isEmpty, !shops.isEmpty else {
            problem = wording.cardNeedsLabel
            return false
        }
        guard card.virtual else {
            problem = wording.cardNotVirtual
            return false
        }
        guard let max = Self.cents(card.maxDollars), max > 0, let auto = Self.cents(card.autoDollars),
              let month = Self.cents(card.monthDollars), month > 0 else {
            problem = wording.limitsInvalid
            return false
        }
        guard auto <= max else {
            problem = wording.autoAboveMax
            return false
        }
        let zip = card.zip.trimmingCharacters(in: .whitespaces)
        guard zip.range(of: #"^\d{5}(-?\d{4})?$"#, options: .regularExpression) != nil else {
            problem = wording.zipInvalid
            return false
        }
        guard let exp = Self.expiry(card.expiry) else {
            problem = wording.expiryInvalid
            return false
        }
        guard !card.name.isEmpty, !card.number.isEmpty, !card.cvv.isEmpty else {
            problem = wording.cardNeedsDetails
            return false
        }
        guard !pin.isEmpty else {
            problem = wording.pinNeeded
            return false
        }
        let body = CardBody(
            label: card.label.trimmingCharacters(in: .whitespaces), hosts: shops, number: card.number,
            expMonth: exp.month, expYear: exp.year, cvv: card.cvv, name: card.name, zip: zip,
            maxCents: max, autoCents: auto, monthCents: month, pin: pin)
        return await put(body, saved: wording.cardSaved)
    }

    /// Saves an opened form.
    public func save(_ form: SecureBoxForm) async -> Bool {
        switch form.kind {
        case .none: return false
        case .login:
            return await saveLogin(
                label: form.label, host: form.host, username: form.username, password: form.password,
                totp: form.totp, pin: form.pin)
        case .card: return await saveCard(form.card, pin: form.pin)
        case .totp(let item): return await setTotp(id: item.id, totp: form.totp, pin: form.pin)
        }
    }

    private func put<Body: Encodable>(_ body: Body, saved: String) async -> Bool {
        busy = true
        status = nil
        problem = nil
        defer { busy = false }
        do {
            let data = try JSONEncoder().encode(body)
            _ = try await engine.call("remote.secure.put", params: data, timeout: .seconds(30))
            status = saved
            await load()
            return true
        } catch {
            problem = SettingsFormat.describe(error)
            return false
        }
    }

    private static func plain(_ value: SettingsJSON) -> Any {
        switch value {
        case .null: return NSNull()
        case .bool(let on): return on
        case .number(let number):
            if number == number.rounded(), abs(number) <= 9_007_199_254_740_992 { return Int64(number) }
            return number
        case .string(let text): return text
        case .array(let items): return items.map { plain($0) }
        case .object(let fields): return fields.mapValues { plain($0) }
        }
    }

    public func set(_ key: String, _ value: SettingsJSON, label: String? = nil, pin: String? = nil) async {
        if let pin, !pin.isEmpty {
            await send(key, value, proof: ["pin": pin], typedPin: true)
            return
        }
        if ownerCheckMode == "pin" {
            problem = nil
            pinAsk = PinAsk(key: key, value: value, problem: nil)
            return
        }
        var proof: [String: Any] = [:]
        if let reply = await challenge(key, value), reply.needed != false {
            switch await ownerCheck(reply, key: key, value: value, label: label ?? key) {
            case .signed(let sig):
                proof = ["challenge": reply.challenge ?? "", "sig": sig]
            case .cancelled:
                await askPin(key, value, wording.cancelledWords)
                return
            case .unavailable:
                await askPin(key, value, wording.unavailableWords)
                return
            }
        }
        await send(key, value, proof: proof, typedPin: false)
    }

    private func helloOnly() async -> Bool {
        guard ownerCheckMode == "hello",
              let data = try? await engine.call("remote.owner.key.status", params: Data("{}".utf8), timeout: .seconds(15)),
              let object = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any]
        else { return false }
        return (object["ownerCheck"] as? [String: Any])?["enrolled"] as? Bool == true
    }

    private func askPin(_ key: String, _ value: SettingsJSON, _ words: String?) async {
        if await helloOnly() {
            pinAsk = nil
            problem = wording.touchIdOnlyRetry
            return
        }
        problem = nil
        pinAsk = PinAsk(key: key, value: value, problem: words)
    }

    private func challenge(_ key: String, _ value: SettingsJSON) async -> ChallengeReply? {
        let body: [String: Any] = ["key": key, "value": Self.plain(value)]
        guard let params = try? JSONSerialization.data(withJSONObject: body),
              let data = try? await engine.call("remote.settings.challenge", params: params, timeout: .seconds(15))
        else { return nil }
        return try? JSONDecoder().decode(ChallengeReply.self, from: data)
    }

    private func ownerCheck(_ reply: ChallengeReply, key: String, value: SettingsJSON, label: String) async -> OwnerCheck {
        guard reply.kind == "settings", let challenge = reply.challenge, let action = reply.action,
              let client = reply.client else { return .unavailable }
        let command: [String: Any] = [
            "command": "signOwnerChallenge", "op": "settings", "kind": "settings", "challenge": challenge,
            "client": client, "action": action, "key": key, "label": label, "value": Self.plain(value),
        ]
        guard let request = try? JSONSerialization.data(withJSONObject: command),
              let answer = try? await ownerCommand(request, .seconds(100)),
              let object = (try? JSONSerialization.jsonObject(with: answer)) as? [String: Any]
        else { return .unavailable }
        if object["status"] as? String == "signed", let text = object["sig"] as? String,
           let sig = (try? JSONSerialization.jsonObject(with: Data(text.utf8))) as? [String: Any] {
            return .signed(sig)
        }
        return object["reason"] as? String == "cancelled" ? .cancelled : .unavailable
    }

    private func send(_ key: String, _ value: SettingsJSON, proof: [String: Any], typedPin: Bool) async {
        var body: [String: Any] = ["key": key, "value": Self.plain(value)]
        body.merge(proof) { _, new in new }
        do {
            let params = try JSONSerialization.data(withJSONObject: body)
            _ = try await engine.call("remote.settings.set", params: params, timeout: .seconds(15))
            pinAsk = nil
            problem = nil
        } catch let error as EngineError {
            if ["unlock_needs_auth", "pin_not_set", "pin_wrong", "pin_locked", "pin_invalid"].contains(error.code) {
                var words: String? = error.message
                if !typedPin, error.code == "unlock_needs_auth" { words = proof.isEmpty ? nil : wording.refusedWords }
                if typedPin { pinAsk = PinAsk(key: key, value: value, problem: words) } else { await askPin(key, value, words) }
            } else {
                problem = error.message
            }
        } catch {
            problem = SettingsFormat.describe(error)
        }
    }

    public func cancelPin() { pinAsk = nil }

    /// Sends the PIN typed for an ask. The field is emptied before the call, and an empty one sends
    /// nothing, since a change with no PIN would start the owner check instead.
    public func confirmPin(_ ask: PinAsk, pin: inout String) {
        let typed = pin
        pin = ""
        guard !typed.isEmpty else { return }
        Task { await set(ask.key, ask.value, pin: typed) }
    }

    /// What a row shows under itself.
    public enum RowNotice: Equatable {
        case pin(PinAsk)
        case problem(String)
    }

    /// The PIN ask of this row, else the last problem where the row may show it.
    ///
    /// - Parameter editing: whether the row holds an unsaved draft; nil for a row without drafts,
    ///   which shows a problem only while no PIN is asked for anywhere.
    public func notice(for key: String, editing: Bool?) -> RowNotice? {
        if let ask = pinAsk, ask.key == key { return .pin(ask) }
        guard let problem, editing ?? (pinAsk == nil) else { return nil }
        return .problem(problem)
    }

    public func setCap(_ key: String, text: String, label: String? = nil) async -> Bool {
        guard let cents = Self.cents(text), cents > 0 else {
            problem = wording.capInvalid
            return false
        }
        await set(key, .number(Double(cents)), label: label)
        await load()
        return pinAsk == nil && problem == nil
    }

    /// Saves a value and answers whether it was accepted, so the row can drop its draft.
    public func saved(_ key: String, _ value: SettingsJSON, label: String? = nil) async -> Bool {
        await set(key, value, label: label)
        return pinAsk == nil && problem == nil
    }

    /// "$25.00" for 2500.
    public nonisolated static func dollarText(cents: Int) -> String {
        "$\(cents / 100).\(cents % 100 < 10 ? "0" : "")\(cents % 100)"
    }

    /// What a card has used this month: its own figure, else the listing's. Nil for anything but a card.
    public func monthSpent(_ item: Item) -> Int? {
        item.kind == "card" ? (item.spentCents ?? spent[item.id]) : nil
    }

    public func monthLeft(_ item: Item, spent: Int) -> Int {
        max(0, (effectiveMonth(item) ?? 0) - spent)
    }

    /// The global caps that would hold back a card's typed limits; nil where the limit is within the cap.
    public func capsHolding(_ card: CardEntry) -> (auto: Int?, month: Int?) {
        var held: (auto: Int?, month: Int?) = (nil, nil)
        if let cap = capAuto, let auto = Self.cents(card.autoDollars), auto > cap { held.auto = cap }
        if let cap = capMonth, let month = Self.cents(card.monthDollars), month > cap { held.month = cap }
        return held
    }

    public func isHeld(_ item: Item) -> Bool {
        (item.held ?? 0) > 0 || (unknown[item.id] ?? 0) > 0
    }

    public func effectiveAuto(_ item: Item) -> Int? {
        guard let own = item.autoCents else { return nil }
        return capAuto.map { min(own, $0) } ?? own
    }

    /// Whether a global cap holds the card's no-question amount down.
    public func autoIsHeld(_ item: Item) -> Bool { effectiveAuto(item) != item.autoCents }

    /// Whether a global cap holds the card's month limit down.
    public func monthIsHeld(_ item: Item) -> Bool { effectiveMonth(item) != item.monthCents }

    public func effectiveMonth(_ item: Item) -> Int? {
        guard let own = item.monthCents else { return nil }
        return capMonth.map { min(own, $0) } ?? own
    }
}

/// What is typed in the secure box's entry form.
public struct SecureBoxForm {
    public enum Kind: Equatable, Sendable {
        case none, login, card
        /// A one-time code for a saved login.
        case totp(SecureBoxModel.Item)
    }

    public let kind: Kind
    public var label = ""
    public var host = ""
    public var username = ""
    public var password = ""
    public var totp = ""
    public var card = SecureBoxModel.CardEntry()
    public var pin = ""

    public init(_ kind: Kind = .none) { self.kind = kind }

    /// Everything typed, for one save. The secrets leave this form first, so a save that fails does not keep them.
    public mutating func takeSecrets() -> SecureBoxForm {
        let typed = self
        username = ""
        password = ""
        totp = ""
        pin = ""
        card.name = ""
        card.number = ""
        card.cvv = ""
        return typed
    }
}
