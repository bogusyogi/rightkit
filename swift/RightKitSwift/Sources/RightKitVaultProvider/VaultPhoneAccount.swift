#if canImport(Observation) && canImport(AuthenticationServices) && !os(watchOS)
import Foundation
import Observation

// Getting a phone into an account. The steps and their order are Rust's (`rightkit-vault-provider-ffi`, `phone_flow`);
// this hands over what the person typed, keeps the keys that come back and holds the screen to draw.

/// What Rust says to draw, and on `done` what to keep.
public struct VaultPhoneScreen: Decodable, Equatable, Sendable {
    /// `signed_up`, `waiting_offer`, `confirm_code`, `waiting_bundle`, `done`, `bound`, `wiped` or `refused`.
    public let screen: String
    public let code: String?
    public let newRecoveryCode: String?
    public let approver: String?
    public let message: String?
    let accountID: String?
    let workerOrigin: String?
    let rootKey: String?
    let signSeed: String?
    let encSeed: String?
    /// On `refused`: what the still open pairing goes on drawing.
    let openScreen: String?
    let pairingCode: String?

    enum CodingKeys: String, CodingKey {
        case screen, approver, message
        case code
        case openScreen = "open_screen"
        case pairingCode = "pairing_code"
        case newRecoveryCode = "new_recovery_code"
        case accountID = "account_id"
        case workerOrigin = "worker_origin"
        case rootKey = "root_key_b64"
        case signSeed = "sign_seed_b64"
        case encSeed = "enc_seed_b64"
    }
}

/// What an open pairing draws: `waiting_offer`, `confirm_code` (with `code`) or `waiting_bundle`.
public struct VaultPairingStep: Equatable, Sendable {
    public let screen: String
    public let code: String?
}

/// What level 1 asks for.
public struct VaultAccountLogin: Sendable {
    public var email: String
    public var accountPassword: String
    public var totp: String

    public init(email: String = "", accountPassword: String = "", totp: String = "") {
        self.email = email
        self.accountPassword = accountPassword
        self.totp = totp
    }

    var fields: [String: Any] {
        var out: [String: Any] = ["email": email, "account_password": accountPassword]
        if !totp.isEmpty { out["totp"] = totp }
        return out
    }
}

/// A Cloudflare sign-in Rust started: open `url` in the system's web sheet and hand back where it lands.
public struct VaultCloudflareSignIn: Sendable {
    public let url: URL
    let pending: String
}

/// Rust's proof that the person holds the Cloudflare account. Opaque and secret; good for one recovery.
public struct VaultCloudflareProof: Sendable {
    let sealed: String
}

private struct CloudflareReply: Decodable {
    let screen: String
    let url: String?
    let pending: String?
    let proof: String?
    let message: String?
}

@available(iOS 17.0, macOS 14.0, *)
@MainActor
@Observable
public final class VaultPhoneAccount {
    public private(set) var screen: VaultPhoneScreen?
    public var busy: Bool { running || pairingCall }
    public private(set) var error: String?
    /// The pairing in progress, as Rust last named it; nil once it is over.
    public private(set) var pairing: VaultPairingStep?

    @ObservationIgnored private let library: any PhoneVaultLibrary
    @ObservationIgnored private let phone: VaultPhoneSync
    @ObservationIgnored private let vaultURL: URL?
    private var running = false
    private var pairingCall = false
    @ObservationIgnored private var join: OwnedJoin?
    /// Moves on every cancel: an answer asked for under an older one changes nothing on screen and adopts nothing.
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private var adoptions = 0
    /// A cancelled pairing's files that could not be removed while another request ran, with `adoptions` at its start.
    @ObservationIgnored private var leftover: Int?
    @ObservationIgnored private var activeRecoveryCode: String?

    public init(library: any PhoneVaultLibrary, vaultURL: URL?, phone: VaultPhoneSync) {
        self.library = library
        self.vaultURL = vaultURL
        self.phone = phone
    }

    private func files() throws -> [String: Any] {
        guard let vaultURL else { throw ProviderError.failed("Vault container is unavailable.") }
        return ["vault_path": vaultURL.path, "state_path": vaultURL.appendingPathExtension("sync").path]
    }

    public func signUp(email: String, accountPassword: String) async {
        await run { ["op": "sign_up", "email": email, "account_password": accountPassword] }
    }

    public func signIn(_ login: VaultAccountLogin, masterPassword: String) async {
        await run {
            try self.files().merging(login.fields) { a, _ in a }
                .merging(["op": "sign_in", "master_password": masterPassword]) { a, _ in a }
        }
    }

    /// Starts the Cloudflare sign-in a recovery needs. State, verifier and scopes are Rust's.
    public func beginCloudflareSignIn(clientID: String, redirectURI: String) async throws -> VaultCloudflareSignIn {
        let reply = try await cloudflare(["op": "cf_begin", "client_id": clientID, "redirect_uri": redirectURI])
        guard reply.screen == "cf_begun", let url = reply.url.flatMap(URL.init(string:)),
              let pending = reply.pending else {
            throw ProviderError.failed(reply.message ?? "incomplete answer")
        }
        return VaultCloudflareSignIn(url: url, pending: pending)
    }

    /// Where the web sheet landed. Rust refuses an answer that is not this sign-in's or that granted nothing.
    public func finishCloudflareSignIn(_ signIn: VaultCloudflareSignIn,
                                       callbackURL: URL) async throws -> VaultCloudflareProof {
        let reply = try await cloudflare(["op": "cf_finish", "pending": signIn.pending,
                                          "callback_url": callbackURL.absoluteString])
        guard reply.screen == "cf_proved", let proof = reply.proof else {
            throw ProviderError.failed(reply.message ?? "incomplete answer")
        }
        return VaultCloudflareProof(sealed: proof)
    }

    /// A step that draws nothing: `screen` stays as it is.
    private func cloudflare(_ request: [String: Any]) async throws -> CloudflareReply {
        let data = try JSONSerialization.data(withJSONObject: request)
        let library = self.library
        let reply = try await Task.detached { try library.phoneAccount(requestJSON: data) }.value
        return try JSONDecoder().decode(CloudflareReply.self, from: reply)
    }

    /// A forgotten master password. The Cloudflare proof supplies the account and its Worker (Contracts v1.4).
    public func recover(proof: VaultCloudflareProof, recoveryCode: String, newPassword: String) async {
        activeRecoveryCode = recoveryCode
        defer { activeRecoveryCode = nil }
        await run {
            try self.files().merging([
                "op": "recover",
                "proof": proof.sealed,
                "recovery_code": recoveryCode,
                "new_password": newPassword,
            ]) { a, _ in a }
        }
    }

    /// Replace a forgotten level-1 email/password login or authenticator, with the Cloudflare proof alone.
    public func recoverBindEmail(proof: VaultCloudflareProof, email: String, accountPassword: String,
                                 totpSeed: String? = nil) async {
        await run {
            var payload: [String: Any] = [
                "op": "recover_bind_email",
                "proof": proof.sealed,
                "email": email,
                "account_password": accountPassword,
            ]
            if let totpSeed, !totpSeed.isEmpty {
                payload["totp_seed"] = totpSeed
            }
            return payload
        }
    }

    public func pair(_ login: VaultAccountLogin, invitation: String) async {
        cancel()
        let current = generation
        pairingCall = true
        defer { if current == generation { pairingCall = false } }
        do {
            let request = try JSONSerialization.data(withJSONObject: try files().merging(login.fields) { a, _ in a }
                .merging(["invitation": invitation]) { a, _ in a })
            let library = self.library
            let begun = try await Task.detached { try library.joinBegin(requestJSON: request) }.value
            // Owned at once: a begin that was cancelled meanwhile closes its handle on the way out.
            let opened = begun.handle.map { OwnedJoin($0, library: library) }
            guard current == generation else { return }
            join = opened
            try await show(begun.reply)
            guard current == generation else { return }
            drawPairing()
        } catch {
            if current == generation { self.error = "Could not start pairing." }
        }
    }

    /// Takes the pairing as far as it can go now; `code` is what the person read off the other device.
    public func step(code: String? = nil) async {
        guard let join, !busy else { return }
        let current = generation
        let adopted = adoptions
        pairingCall = true
        defer { if current == generation { pairingCall = false } }
        do {
            let reply = try await Task.detached { try join.step(code: code) }.value
            guard current == generation else { return discardLate(reply, adoptedBefore: adopted) }
            try await show(reply)
            guard current == generation else { return }
            drawPairing()
        } catch {
            if current == generation { self.error = "Pairing was refused." }
        }
    }

    /// Ends the pairing on screen. A call still out keeps its handle alive and closes it when it returns.
    public func cancel() {
        generation += 1
        pairingCall = false
        join = nil
        pairing = nil
        screen = nil
        error = nil
    }

    /// Rust writes the vault files inside the step that answers `done`. When that answer is for a cancelled pairing they
    /// are removed, unless something has been adopted since. While another request runs that waits for its end; that
    /// request installs nothing, because Rust never writes over a vault.
    private func discardLate(_ reply: Data, adoptedBefore: Int) {
        guard (try? JSONDecoder().decode(VaultPhoneScreen.self, from: reply))?.screen == "done" else { return }
        leftover = adoptedBefore
        if !running { discardLeftover() }
    }

    private func discardLeftover() {
        guard let adoptedBefore = leftover else { return }
        leftover = nil
        guard adoptions == adoptedBefore, var request = try? files() else { return }
        request["op"] = "wipe"
        guard let data = try? JSONSerialization.data(withJSONObject: request) else { return }
        // Local file removal only; done here so that no new pairing starts in between.
        _ = try? library.phoneAccount(requestJSON: data)
    }

    private func drawPairing() {
        guard let next = screen else { return }
        switch next.screen {
        case "refused":
            pairing = next.openScreen.map { VaultPairingStep(screen: $0, code: next.pairingCode) }
        case "done":
            pairing = nil
        default:
            pairing = VaultPairingStep(screen: next.screen, code: next.code)
        }
        if pairing == nil { join = nil }
    }

    private func run(_ request: () throws -> [String: Any]) async {
        guard !busy else { return }
        running = true
        error = nil
        defer {
            running = false
            discardLeftover()
        }
        do {
            var data = try JSONSerialization.data(withJSONObject: try request())
            defer { data.resetBytes(in: 0..<data.count) }
            let sent = data
            let library = self.library
            var reply = try await Task.detached { try library.phoneAccount(requestJSON: sent) }.value
            defer { reply.resetBytes(in: 0..<reply.count) }
            try await show(reply)
        } catch {
            self.error = "That did not work. Try again."
        }
    }

    private func show(_ reply: Data) async throws {
        let next = try JSONDecoder().decode(VaultPhoneScreen.self, from: reply)
        screen = next
        error = next.screen == "refused" ? next.message : nil
        guard next.screen == "done" else { return }
        guard let account = next.accountID, let origin = next.workerOrigin,
              let root = next.rootKey.flatMap({ Data(base64Encoded: $0) }),
              let sign = next.signSeed.flatMap({ Data(base64Encoded: $0) }),
              let enc = next.encSeed.flatMap({ Data(base64Encoded: $0) }) else {
            throw ProviderError.failed("incomplete answer")
        }
        let pendingRecovery: VaultPendingRecoveryCodes? =
            if let oldCode = activeRecoveryCode, let newCode = next.newRecoveryCode, !oldCode.isEmpty, !newCode.isEmpty {
                VaultPendingRecoveryCodes(oldCode: oldCode, newCode: newCode)
            } else {
                nil
            }
        let current = generation
        adoptions += 1
        try await phone.adopt(account: account, origin: origin, signSeed: sign, encSeed: enc, rootKey: root,
                              pendingRecovery: pendingRecovery)
        if current == generation { join = nil }
    }
}

/// The one owner of a pairing handle. It is closed once, when the last reference goes, and a running step holds one.
private final class OwnedJoin: @unchecked Sendable {
    private let handle: OpaquePointer
    private let library: any PhoneVaultLibrary

    init(_ handle: OpaquePointer, library: any PhoneVaultLibrary) {
        self.handle = handle
        self.library = library
    }

    /// One at a time: `busy` on the main actor admits no second step of the same pairing.
    func step(code: String?) throws -> Data {
        try withExtendedLifetime(self) { try library.joinStep(handle, code: code) }
    }

    deinit { library.joinClose(handle) }
}
#endif
