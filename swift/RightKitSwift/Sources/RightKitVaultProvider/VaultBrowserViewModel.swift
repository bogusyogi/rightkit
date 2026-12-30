#if canImport(Observation) && canImport(AuthenticationServices) && !os(watchOS)
import Foundation
import Observation

/// Host-app view model for browsing, searching, revealing, creating, editing, and deleting vault items,
/// generating one-time codes (TOTP), and creating passkeys via `VaultWriter` (host app only; never in the extension).
@available(iOS 17.0, macOS 14.0, *)
@MainActor
@Observable
public final class VaultBrowserViewModel<Library: VaultCopyItemLibrary> {
    public private(set) var items: [VaultItemSummary] = []
    public var searchQuery: String = ""
    public var selectedKind: VaultItemKind? = nil
    public var selectedItemID: String? = nil
    public private(set) var isLoading = false
    public private(set) var lastError: String?

    /// Transient revealed secrets for the currently inspected item; cleared immediately on lock or selection change.
    public private(set) var revealedPassword: PasswordFill?
    public private(set) var revealedCard: CardFill?
    public private(set) var revealedAddress: AddressFill?
    public private(set) var pendingPasskeyHandoff: PasskeyRegistrationHandoff?

    @ObservationIgnored private let library: Library
    @ObservationIgnored private let vaultURL: URL?
    @ObservationIgnored private let session: VaultSessionLockController
    @ObservationIgnored private let writer: VaultWriter<Library>?
    @ObservationIgnored private let mutationAdapter: VaultRecordMutationAdapter?

    public init(
        library: Library,
        vaultURL: URL?,
        session: VaultSessionLockController,
        writer: VaultWriter<Library>? = nil,
        mutationAdapter: VaultRecordMutationAdapter? = nil
    ) {
        self.library = library
        self.vaultURL = vaultURL
        self.session = session
        self.writer = writer
        self.mutationAdapter = mutationAdapter
        session.registerOnLock { [weak self] in
            self?.clearSessionStateOnLock()
        }
    }

    /// Items filtered by current search query and selected category.
    public var filteredItems: [VaultItemSummary] {
        VaultSearchEngine.filter(items, query: searchQuery, kind: selectedKind)
    }

    public var selectedItem: VaultItemSummary? {
        guard let selectedItemID else { return nil }
        return items.first(where: { $0.id == selectedItemID })
    }

    public func selectItem(_ id: String?) {
        if selectedItemID != id {
            hideSecrets()
        }
        selectedItemID = id
    }

    /// Loads non-secret summaries (logins, passkeys, cards, addresses) from the sealed vault using the unlocked session key.
    public func reload() async {
        guard let vaultURL else {
            lastError = "Vault container is unavailable."
            return
        }
        isLoading = true
        lastError = nil
        defer { isLoading = false }
        do {
            try library.checkABI()
            let loaded: [VaultItemSummary] = try await session.withActiveRootKey { key in
                let handle = try self.library.open(path: vaultURL.path, key: key)
                defer { self.library.close(handle) }
                var idJSON = try self.library.identities(handle)
                defer { idJSON.resetBytes(in: 0..<idJSON.count) }
                let identities = try VaultIdentities.decode(idJSON)

                var out: [VaultItemSummary] = []
                out.append(contentsOf: identities.passwords.map { VaultItemSummary.login($0) })
                out.append(contentsOf: identities.passkeys.map { VaultItemSummary.passkey($0) })

                if let fillItems = try? VaultCopyAnswer.decode(FillItems.self, { try self.library.fillItems(handle) }) {
                    out.append(contentsOf: fillItems.cards.map { VaultItemSummary.card($0) })
                    out.append(contentsOf: fillItems.addresses.map { VaultItemSummary.address($0) })
                }
                return out.sorted { lhs, rhs in
                    lhs.title.localizedCaseInsensitiveCompare(rhs.title) == .orderedAscending
                }
            }
            items = loaded
        } catch {
            lastError = "Could not read vault items."
        }
    }

    /// Reveals the password for a login item inside the active unlocked session (one-shot selected reader).
    public func revealPassword(for item: VaultItemSummary) async {
        guard item.kind == .login, let vaultURL, let origin = item.origins.first else { return }
        hideSecrets()
        lastError = nil
        do {
            try library.checkABI()
            let fill: PasswordFill = try await session.withActiveRootKey { key in
                let answer = try VaultCopyAnswer.decode(BrowserPasswordAnswer.self) {
                    try self.library.selectedPasswordFill(
                        path: vaultURL.path,
                        key: key,
                        recordID: item.recordID,
                        serviceURL: origin,
                        expectedUser: item.subtitle.isEmpty ? nil : item.subtitle
                    )
                }
                return PasswordFill(user: answer.user, password: answer.password)
            }
            revealedPassword = fill
        } catch {
            lastError = "Could not reveal password."
        }
    }

    /// Reveals a payment card's number and CVC inside the active unlocked session.
    public func revealCard(for item: VaultItemSummary) async {
        guard item.kind == .card, let vaultURL else { return }
        hideSecrets()
        lastError = nil
        do {
            try library.checkABI()
            let card: CardFill = try await session.withActiveRootKey { key in
                let handle = try self.library.open(path: vaultURL.path, key: key)
                defer { self.library.close(handle) }
                return try VaultCopyAnswer.decode(CardFill.self) {
                    try self.library.cardFill(handle, recordID: item.recordID)
                }
            }
            revealedCard = card
        } catch {
            lastError = "Could not reveal card details."
        }
    }

    /// Reveals an address item's structured lines inside the active unlocked session.
    public func revealAddress(for item: VaultItemSummary) async {
        guard item.kind == .address, let vaultURL, let addressID = item.addressID else { return }
        hideSecrets()
        lastError = nil
        do {
            try library.checkABI()
            let address: AddressFill = try await session.withActiveRootKey { key in
                let handle = try self.library.open(path: vaultURL.path, key: key)
                defer { self.library.close(handle) }
                return try VaultCopyAnswer.decode(AddressFill.self) {
                    try self.library.addressFill(handle, recordID: item.recordID, addressID: addressID)
                }
            }
            revealedAddress = address
        } catch {
            lastError = "Could not read address."
        }
    }

    /// Clears all revealed secrets from memory immediately.
    public func hideSecrets() {
        revealedPassword = nil
        revealedCard = nil
        revealedAddress = nil
    }

    /// Saves a new login via `VaultWriter` (host app only) and atomically refreshes `ASCredentialIdentityStore`.
    @discardableResult
    public func saveNewLogin(_ draft: VaultLoginDraft) async throws -> String {
        guard let writer else { throw ProviderError.failed("Vault writer is unavailable.") }
        guard let normalized = draft.normalizedOrigin,
              let verified = PlatformVerifiedOrigin(platformReported: normalized) else {
            throw ProviderError.refused("Enter a valid HTTPS site address.")
        }
        let login = NewLogin(
            origin: verified,
            title: draft.title.trimmingCharacters(in: .whitespacesAndNewlines),
            username: draft.username.trimmingCharacters(in: .whitespacesAndNewlines),
            password: draft.password
        )
        let id = try await session.withActiveRootKey { key in
            try await writer.saveLogin(login, rootKey: key)
        }
        await session.notifyVaultMutated()
        await reload()
        return id
    }

    /// Updates an existing login via the injected SQLite record-store adapter (wired when Lane F publishes update FFI).
    public func updateLogin(_ draft: VaultLoginDraft) async throws {
        guard let mutationAdapter else {
            throw ProviderError.failed("Editing existing items requires the SQLite record-store FFI update.")
        }
        try await session.withActiveRootKey { key in
            try await mutationAdapter.updateLogin(draft, rootKey: key)
        }
        await session.notifyVaultMutated()
        await reload()
    }

    /// Deletes an item via the injected SQLite record-store adapter (wired when Lane F publishes delete FFI).
    public func deleteItem(recordID: String) async throws {
        guard let mutationAdapter else {
            throw ProviderError.failed("Deleting items requires the SQLite record-store FFI update.")
        }
        hideSecrets()
        try await session.withActiveRootKey { key in
            try await mutationAdapter.deleteItem(recordID: recordID, rootKey: key)
        }
        await session.notifyVaultMutated()
        await reload()
    }

    /// Creates a synced passkey in the host app through `VaultWriter.createPasskey` (never in the AutoFill extension).
    @discardableResult
    public func createPasskey(_ draft: VaultPasskeyDraft) async throws -> PasskeyRegistration {
        guard let writer else { throw ProviderError.failed("Vault writer is unavailable.") }
        guard let origin = draft.normalizedOrigin else {
            throw ProviderError.refused("Enter a valid relying party domain.")
        }
        // Without the website's own request the website never learns of the passkey, so none is made.
        guard draft.clientDataHash.count == 32 else {
            throw ProviderError.refused("The website's request is missing. Start again from the website.")
        }
        let userHandle = draft.userHandle.isEmpty
            ? Data((0..<16).map { _ in UInt8.random(in: 0...255) })
            : draft.userHandle
        let request = PasskeyRegistrationRequest(
            rpID: draft.rpID.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
            clientDataHash: draft.clientDataHash,
            userName: draft.userName.trimmingCharacters(in: .whitespacesAndNewlines),
            userHandle: userHandle,
            supportedAlgorithms: draft.supportedAlgorithms
        )
        guard session.isUnlocked else { throw ProviderError.needsApp(.notEnrolled) }
        try await session.verifyPerson(reason: writer.reasons.createPasskey(request.rpID))
        let registration = try await session.withActiveRootKey { key in
            try await writer.createPasskey(request, verifiedOrigin: origin, rootKey: key)
        }
        pendingPasskeyHandoff = nil
        await session.notifyVaultMutated()
        await reload()
        return registration
    }

    /// Accepts an incoming `ward://passkey/create?...` handoff URL from the strictly read-only AutoFill extension.
    @discardableResult
    public func handleIncomingURL(_ url: URL, scheme: String = "ward") -> Bool {
        guard let handoff = PasskeyRegistrationHandoff.parse(url: url, expectedScheme: scheme) else {
            return false
        }
        pendingPasskeyHandoff = handoff
        return true
    }

    public func clearPendingPasskeyHandoff() {
        pendingPasskeyHandoff = nil
    }

    #if canImport(CryptoKit)
    /// Computes the live RFC 6238 TOTP reading for an item carrying an `otpauth://` URI or Base32 secret.
    public func totpReading(for item: VaultItemSummary, at date: Date = Date()) -> TOTPReading? {
        guard let raw = item.totpURI, let config = try? TOTPConfiguration(parsing: raw) else { return nil }
        return TOTPGenerator.generate(configuration: config, at: date)
    }
    #endif

    private func clearSessionStateOnLock() {
        hideSecrets()
        items = []
        selectedItemID = nil
        searchQuery = ""
    }
}

private struct BrowserPasswordAnswer: Decodable {
    let user: String
    let password: String
}

/// Password generator view model delegating all generation to the Rust core (`rkvp_generate_password`).
@MainActor
@Observable
public final class VaultPasswordGeneratorViewModel<Library: VaultCopyItemLibrary> {
    public var length: Int = 20
    public var includeLower: Bool = true
    public var includeUpper: Bool = true
    public var includeDigits: Bool = true
    public var includeSymbols: Bool = true
    public var avoidAmbiguous: Bool = true
    public private(set) var generatedPassword: String = ""
    public private(set) var lastError: String?

    @ObservationIgnored private let library: Library

    public init(library: Library) {
        self.library = library
    }

    public var strength: PasswordStrengthBand {
        PasswordStrengthBand.evaluate(generatedPassword)
    }

    public var currentOptions: PasswordGenerationOptions {
        PasswordGenerationOptions(
            length: max(8, min(128, length)),
            lower: includeLower,
            upper: includeUpper,
            digits: includeDigits,
            symbols: includeSymbols,
            avoidAmbiguous: avoidAmbiguous
        )
    }

    public func generate() {
        lastError = nil
        do {
            generatedPassword = try library.generatePassword(currentOptions)
        } catch {
            lastError = "Could not generate a password."
        }
    }

    public func clear() {
        generatedPassword = ""
        lastError = nil
    }
}
#endif
