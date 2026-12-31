#if canImport(AuthenticationServices) && !os(watchOS)
import AuthenticationServices
import Foundation
import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

// The principal class of a credential provider extension for a vault of passwords and passkeys, on iOS and macOS. It maps
// the system's requests onto a `CredentialBackend` and maps what the backend answers, or refuses, back onto the system.
// The host supplies the backend, the words it shows and the views; the rules below are fixed here.
//
//  * With no stored key the person types the master password, which counts as the verification for that one request.
//  * Every fill needs a fresh verification of the person, which needs UI: the "without user interaction" entry point always
//    answers `userInteractionRequired`, and the interactive one does the work.
//  * The backend is always wrapped in `VerifiedBackend`, which checks fills and assertions (see it for registrations).
//  * One request at a time, each ended once. A second tap within a request is ignored; a new request from the system
//    replaces the one before it.
//  * A stale identity (the vault no longer holds the record) is removed from the identity store and the request is
//    cancelled with `credentialIdentityNotFound`.

/// What the host hands the controller: the backend, and the sync coordinator used to forget a stale identity.
public struct ProviderEnvironment: Sendable {
    public let backend: CredentialBackend
    public let identitySync: IdentitySyncCoordinator?

    public let signals: PasskeySignalQueue?
    /// Fetches what other devices saved while the person is verified, and sends what is saved here.
    public let vaultSync: VaultAutoFillSync?

    public init(backend: CredentialBackend, identitySync: IdentitySyncCoordinator?,
                signals: PasskeySignalQueue? = nil, vaultSync: VaultAutoFillSync? = nil) {
        self.vaultSync = vaultSync
        self.backend = backend
        self.identitySync = identitySync
        self.signals = signals
    }
}

/// The phase of work the extension is showing. The host supplies the words.
public enum VaultProviderPhase: Sendable, Equatable {
    case verifying
    case creatingPasskey
    case saving
}

/// What the controller was doing when a request failed.
public enum VaultProviderTask: Sendable, Equatable {
    case fill, save, createPasskey
}

/// Why a request failed, for the host's words. It names no login, value or vault detail.
public enum VaultProviderFailure: Sendable, Equatable {
    /// The person was not verified.
    case verificationFailed
    /// The vault no longer holds what was asked for.
    case notFound
    /// The login offered for an update changed first. Nothing was written.
    case itemChanged
    /// The vault or the request was refused: the site, the user name or the request itself does not fit.
    case refused
    /// Nothing here could answer.
    case unavailable
    case failed

    init(_ error: Error) {
        switch error as? ProviderError {
        case .verificationFailed?: self = .verificationFailed
        case .recordNotFound?: self = .notFound
        case .itemChanged?: self = .itemChanged
        case .refused?: self = .refused
        case .unavailable?: self = .unavailable
        default: self = .failed
        }
    }
}

/// A value the person can insert into a text field, chosen from one login.
public enum VaultTextField: Sendable, Equatable {
    case username, password, oneTimeCode
}

@available(iOS 17.0, macOS 14.0, *)
open class VaultProviderController: ASCredentialProviderViewController {
    /// Builds the backend for this device and platform. nil means "not configured": every request is cancelled.
    open func makeEnvironment() -> ProviderEnvironment? { nil }

    /// Shows the phase of work. The default shows nothing.
    open func showPhase(_ phase: VaultProviderPhase) {}

    /// Lets the person choose one login. The default cancels the request.
    open func presentCandidates(_ candidates: [PasswordIdentityRecord],
                                onSelect: @escaping (PasswordIdentityRecord) -> Void,
                                onCancel: @escaping () -> Void) {
        onCancel()
    }

    /// Lets the person choose a passkey or a login for a site that asked for a passkey. The default offers the logins.
    /// Called again, with the list as it is now, when another device's change arrives while it is open.
    open func presentSignInChoices(_ choices: VaultSignInChoices, onPasskey: @escaping (PasskeyIdentityRecord) -> Void,
                                   onPassword: @escaping (PasswordIdentityRecord) -> Void,
                                   onCancel: @escaping () -> Void) {
        presentCandidates(choices.passwords, onSelect: onPassword, onCancel: onCancel)
    }

    /// Explains that the request needs the host app. The default cancels the request with `userInteractionRequired`.
    open func presentNeedsApp(_ reason: NeedsAppReason) {
        cancel(.userInteractionRequired)
    }

    /// Asks for the master password, because no key is stored. `wrongPassword` is true after one that did not open the
    /// vault. The default ends the request as `presentNeedsApp(.deviceUnlockOff)` does.
    open func presentMasterPassword(wrongPassword: Bool, onSubmit: @escaping (String) -> Void,
                                    onCancel: @escaping () -> Void) {
        presentNeedsApp(.deviceUnlockOff)
    }

    /// Asks before a passkey is made. The default goes ahead: the person already chose this provider in the system sheet.
    open func presentNewPasskey(rpID: String, userName: String, onCreate: @escaping () -> Void,
                                onCancel: @escaping () -> Void) {
        onCreate()
    }

    /// Asks before a login from the system's save sheet is written. The default cancels.
    open func presentSavePassword(site: String, userName: String, onSave: @escaping () -> Void,
                                  onCancel: @escaping () -> Void) {
        onCancel()
    }

    /// True to be asked, before a save, whether to update the one login of the site that has this user name. A host that
    /// answers true overrides `presentPasswordUpdate`. False saves a new login, as `presentSavePassword` promised.
    open var offersPasswordUpdate: Bool { false }

    /// Lets the person choose what becomes of a password for a login that is already saved: `onUpdate` replaces the
    /// password of the login `title` (the old one stays in its history), `onSaveNew` keeps it and saves a second one.
    /// The default cancels, and nothing is written.
    open func presentPasswordUpdate(site: String, userName: String, title: String, onUpdate: @escaping () -> Void,
                                    onSaveNew: @escaping () -> Void, onCancel: @escaping () -> Void) {
        onCancel()
    }

    /// Says why a fill, a save or a passkey creation failed. `onClose` ends the request with the system's error; call it
    /// when the person closes what you show. The default ends it at once.
    open func presentFailure(_ failure: VaultProviderFailure, during task: VaultProviderTask,
                             onClose: @escaping () -> Void) {
        onClose()
    }

    /// Offers one generated password. The default cancels.
    open func presentGeneratedPassword(_ password: String, onUse: @escaping () -> Void,
                                       onCancel: @escaping () -> Void) {
        onCancel()
    }

    /// Lets the person pick a login and which of its values to use. The default cancels.
    open func presentEntries(_ entries: [LoginEntry], oneTimeCodesOnly: Bool,
                             onSelect: @escaping (LoginEntry, VaultTextField) -> Void,
                             onCancel: @escaping () -> Void) {
        onCancel()
    }

    /// Says that the vault has nothing for `sites` (a login, or a one-time code). `onClose` ends the request. The default
    /// ends it at once.
    open func presentNoMatch(sites: [String], oneTimeCodesOnly: Bool, onClose: @escaping () -> Void) {
        onClose()
    }

    /// A new password, made by the vault core with no vault open. nil when the host cannot.
    open func generatePassword(rules: String?) -> String? { nil }

    private var environment: ProviderEnvironment?
    private var task = VaultProviderTask.fill
    /// The failure on screen, if any: its close ends the request once, and only while nothing else has ended it.
    private var openFailure: UInt64?
    /// What closing that failure ends the request with.
    private var failureCode = ASExtensionError.Code.failed
    private var offerOpen = false
    private var failureCount: UInt64 = 0
    lazy var requests = ProviderRequests(
        askPassword: { [weak self] wrong, submit, cancel in
            self?.presentMasterPassword(wrongPassword: wrong, onSubmit: { password in
                self?.showPhase(.verifying)
                submit(password)
            }, onCancel: cancel)
        },
        cancelled: { [weak self] in self?.cancel(.userCanceled) },
        failed: { [weak self] error, stale in await self?.fail(error, stale: stale) })

    /// Set by tests, which have no extension context.
    var cancelSystemRequest: ((NSError) -> Void)?
    /// Set by tests: the system's context of the request being made.
    var systemContext: (() -> NSExtensionContext)?
    /// The context of the request not yet ended, if any.
    private var unanswered: NSExtensionContext?
    /// Counts the system's requests. What an earlier one showed or waits for does nothing for a later one.
    private var requestNumber: UInt64 = 0
    /// A list is on screen and nothing was chosen from it: a newer one may take its place.
    private var listOpen = false

    /// Every entry point of the system calls this first. An earlier request that is still open is dropped. One with a
    /// context of its own is ended here; one that shares this request's context ends with it, once.
    private func begin() {
        #if canImport(UIKit)
        let base: UIViewController = self
        #else
        let base: NSViewController = self
        #endif
        let context = systemContext?() ?? base.extensionContext
        requestNumber &+= 1
        if let earlier = unanswered, earlier !== context {
            let code = openFailure != nil ? failureCode : .userCanceled
            let error = NSError(domain: ASExtensionErrorDomain, code: code.rawValue)
            if let cancelSystemRequest { cancelSystemRequest(error) } else { earlier.cancelRequest(withError: error) }
        }
        openFailure = nil
        offerOpen = false
        listOpen = false
        requests.end()
        environment?.vaultSync?.drop()
        unanswered = context
    }

    /// `action`, only while the request that asks for it is still the one being served.
    private func current(_ action: @escaping () -> Void) -> () -> Void {
        let asked = requestNumber
        return { [weak self] in
            guard self?.requestNumber == asked else { return }
            action()
        }
    }

    // A dismissed sheet keeps no key, and a failure still on screen ends its request. A subclass that overrides this
    // calls `super`.
    #if canImport(UIKit)
    open override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        dismissed()
    }
    #elseif canImport(AppKit)
    open override func viewDidDisappear() {
        super.viewDidDisappear()
        dismissed()
    }
    #endif

    private func dismissed() {
        if openFailure != nil { return cancel(failureCode) }
        unanswered = nil
        listOpen = false
        requests.end()
        environment?.vaultSync?.drop()
    }

    // MARK: Views

    private var hosted: [AnyObject] = []

    /// Shows `content` as the controller's one child view, replacing what an earlier call showed. `macOSContentSize` sets
    /// `preferredContentSize` on macOS, where the system sizes the extension's window by it; iOS ignores it.
    public final func embed<Content: View>(_ content: Content, macOSContentSize: CGSize? = nil) {
        for old in hosted {
            #if canImport(UIKit)
            if let controller = old as? UIViewController {
                controller.willMove(toParent: nil)
                controller.view.removeFromSuperview()
                controller.removeFromParent()
            }
            #elseif canImport(AppKit)
            if let controller = old as? NSViewController {
                controller.view.removeFromSuperview()
                controller.removeFromParent()
            }
            #endif
        }
        hosted.removeAll()
        #if canImport(UIKit)
        let host = UIHostingController(rootView: content)
        addChild(host)
        host.view.frame = view.bounds
        host.view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(host.view)
        host.didMove(toParent: self)
        hosted.append(host)
        #elseif canImport(AppKit)
        if let macOSContentSize { preferredContentSize = macOSContentSize }
        let host = NSHostingController(rootView: content)
        addChild(host)
        host.view.frame = view.bounds
        host.view.autoresizingMask = [.width, .height]
        view.addSubview(host.view)
        hosted.append(host)
        #endif
    }

    // MARK: Requests

    open override func provideCredentialWithoutUserInteraction(for credentialRequest: any ASCredentialRequest) {
        begin()
        cancel(.userInteractionRequired)
    }

    open override func prepareInterfaceToProvideCredential(for credentialRequest: any ASCredentialRequest) {
        begin()
        showPhase(.verifying)
        if #available(iOS 18.0, macOS 15.0, *),
           let identity = credentialRequest.credentialIdentity as? ASOneTimeCodeCredentialIdentity {
            completeCode(identity: identity)
        } else if let request = credentialRequest as? ASPasskeyCredentialRequest,
           let identity = request.credentialIdentity as? ASPasskeyCredentialIdentity {
            assertPasskey(request: request, identity: identity)
        } else if let identity = credentialRequest.credentialIdentity as? ASPasswordCredentialIdentity {
            fill(identity: identity)
        } else {
            cancel(.failed)
        }
    }

    open override func prepareCredentialList(for serviceIdentifiers: [ASCredentialServiceIdentifier]) {
        begin()
        let asked = requestNumber
        showPhase(.verifying)
        let urls = serviceIdentifiers.map { Self.serviceURL(of: $0) }
        fetchAhead()
        run(stale: nil) { backend in
            let candidates = try await backend.passwordCandidates(forServiceURLs: urls)
            guard self.requestNumber == asked else { return nil }
            if candidates.isEmpty {
                self.offerNothing(for: serviceIdentifiers, oneTimeCodesOnly: false)
            } else {
                self.offerCandidates(candidates, serviceURLs: urls)
            }
            self.whenNewer(asked) { listing in
                let now = listing.choices(forServiceURLs: urls).passwords
                guard now != candidates, !now.isEmpty else { return }
                self.offerCandidates(now, serviceURLs: urls)
            }
            return nil
        }
    }

    /// The person chose this provider for a site that asked for a passkey.
    open override func prepareCredentialList(for serviceIdentifiers: [ASCredentialServiceIdentifier],
                                             requestParameters: ASPasskeyCredentialRequestParameters) {
        begin()
        let asked = requestNumber
        showPhase(.verifying)
        let urls = serviceIdentifiers.map { Self.serviceURL(of: $0) }
        let rpID = requestParameters.relyingPartyIdentifier
        let allowed = requestParameters.allowedCredentials
        let hash = requestParameters.clientDataHash
        fetchAhead()
        run(stale: nil) { backend in
            let choices = try await backend.signInChoices(forServiceURLs: urls, rpID: rpID, allowed: allowed)
            guard self.requestNumber == asked else { return nil }
            if choices.isEmpty {
                self.offerNothing(for: serviceIdentifiers, oneTimeCodesOnly: false)
            } else {
                self.offer(choices, serviceURLs: urls, clientDataHash: hash)
            }
            self.whenNewer(asked) { listing in
                let now = listing.choices(forServiceURLs: urls, rpID: rpID, allowed: allowed)
                guard now != choices, !now.isEmpty else { return }
                self.offer(now, serviceURLs: urls, clientDataHash: hash)
            }
            return nil
        }
    }

    private func offer(_ choices: VaultSignInChoices, serviceURLs: [String], clientDataHash: Data) {
        listOpen = true
        let asked = requestNumber
        presentSignInChoices(choices, onPasskey: { [weak self] chosen in
            guard let self, self.requestNumber == asked else { return }
            self.listOpen = false
            self.showPhase(.verifying)
            self.sign(PasskeyAssertRequest(rpID: chosen.rpID, clientDataHash: clientDataHash,
                                           credentialID: chosen.credentialID, expectedUserHandle: chosen.userHandle),
                      stale: nil)
        }, onPassword: chosenLogin(serviceURLs: serviceURLs), onCancel: current { [weak self] in
            self?.cancel(.userCanceled)
        })
    }

    /// Asks for other devices' changes while the person is being verified.
    private func fetchAhead() { readyEnvironment()?.vaultSync?.prepare() }

    /// `show` gets the vault's list once other devices' changes are in it, if the list on screen is still waiting.
    private func whenNewer(_ asked: UInt64, _ show: @escaping (VaultIdentities) -> Void) {
        guard let environment, let sync = environment.vaultSync else { return }
        let identities = environment.identitySync
        let ticket = identities?.generation.current ?? 0
        let signedIn = sync.signedInCheck()
        Task { @MainActor [weak self] in
            guard let listing = await sync.newer(), let self, self.requestNumber == asked else { return }
            await identities?.remember(IdentityRecord.records(from: listing), since: ticket, while: signedIn)
            guard self.requestNumber == asked, self.listOpen else { return }
            show(listing)
        }
    }

    /// What was saved here goes to the other devices now, not at the app's next pass.
    private func sendSaved() { environment?.vaultSync?.send() }

    open override func prepareInterface(forPasskeyRegistration registrationRequest: any ASCredentialRequest) {
        begin()
        showPhase(.creatingPasskey)
        guard let request = registrationRequest as? ASPasskeyCredentialRequest,
              let identity = request.credentialIdentity as? ASPasskeyCredentialIdentity else {
            cancel(.failed)
            return
        }
        let asked = PasskeyRegistrationRequest(
            rpID: identity.relyingPartyIdentifier,
            clientDataHash: request.clientDataHash,
            userName: identity.userName,
            userHandle: identity.userHandle,
            // `ASCOSEAlgorithmIdentifier` is a typed enum over an integer; `rawValue` is the COSE number (ES256 is -7).
            supportedAlgorithms: request.supportedAlgorithms.map { $0.rawValue },
            excludedCredentialIDs: excludedIDs(of: request)
        )
        presentNewPasskey(rpID: asked.rpID, userName: asked.userName, onCreate: current { [weak self] in
            self?.create(asked)
        }, onCancel: current { [weak self] in
            self?.cancel(.userCanceled)
        })
    }

    private func excludedIDs(of request: ASPasskeyCredentialRequest) -> [Data] {
        guard #available(iOS 18.0, macOS 15.0, *) else { return [] }
        return request.excludedCredentials?.map { $0.credentialID } ?? []
    }

    private func create(_ asked: PasskeyRegistrationRequest) {
        showPhase(.creatingPasskey)
        run(task: .createPasskey, stale: nil) { backend in
            let made = try await backend.registerPasskey(asked)
            self.sendSaved()
            await self.remember(.passkey(recordID: Base64URL.encode(made.credentialID), rpID: asked.rpID,
                                         userName: asked.userName, credentialID: made.credentialID,
                                         userHandle: asked.userHandle))
            let credential = ASPasskeyRegistrationCredential(
                relyingParty: asked.rpID,
                clientDataHash: asked.clientDataHash,
                credentialID: made.credentialID,
                attestationObject: made.attestationObject
            )
            return { await self.extensionContext.completeRegistrationRequest(using: credential) }
        }
    }

    private func remember(_ record: IdentityRecord) async {
        guard let identities = environment?.identitySync else { return }
        await identities.remember([record], since: identities.generation.current,
                                  while: environment?.vaultSync?.signedInCheck() ?? { true })
    }

    // MARK: One-time codes and text

    @available(iOS 18.0, macOS 15.0, *)
    open override func prepareOneTimeCodeCredentialList(for serviceIdentifiers: [ASCredentialServiceIdentifier]) {
        begin()
        let asked = requestNumber
        showPhase(.verifying)
        let urls = serviceIdentifiers.map { Self.serviceURL(of: $0) }
        run(stale: nil) { backend in
            let entries = try await backend.loginEntries(forServiceURLs: urls, codesOnly: true)
            guard self.requestNumber == asked else { return nil }
            guard !entries.isEmpty else {
                self.offerNothing(for: serviceIdentifiers, oneTimeCodesOnly: true)
                return nil
            }
            self.presentEntries(entries, oneTimeCodesOnly: true, onSelect: { [weak self] entry, _ in
                guard self?.requestNumber == asked else { return }
                self?.completeCode(recordID: entry.recordID, serviceURL: entry.origin, stale: nil)
            }, onCancel: self.current { [weak self] in self?.cancel(.userCanceled) })
            return nil
        }
    }

    @available(iOS 18.0, macOS 15.0, *)
    private func completeCode(identity: ASOneTimeCodeCredentialIdentity) {
        guard let recordID = identity.recordIdentifier else {
            cancel(.credentialIdentityNotFound)
            return
        }
        let service = ServiceIdentifierValue(
            kind: identity.serviceIdentifier.type == .domain ? .domain : .url,
            identifier: identity.serviceIdentifier.identifier
        )
        completeCode(recordID: recordID, serviceURL: service.expectedURL,
                     stale: .oneTimeCode(recordID: recordID, service: service, label: identity.label))
    }

    @available(iOS 18.0, macOS 15.0, *)
    private func completeCode(recordID: String, serviceURL: String, stale: IdentityRecord?) {
        run(stale: stale) { backend in
            let code = try await backend.oneTimeCode(recordID: recordID, serviceURL: serviceURL)
            return {
                await self.extensionContext.completeOneTimeCodeRequest(using: ASOneTimeCodeCredential(code: code))
            }
        }
    }

    #if os(iOS)
    @available(iOS 18.0, *)
    open override func prepareInterfaceForUserChoosingTextToInsert() {
        begin()
        let asked = requestNumber
        showPhase(.verifying)
        run(stale: nil) { backend in
            let entries = try await backend.loginEntries(forServiceURLs: [], codesOnly: false)
            guard self.requestNumber == asked else { return nil }
            self.presentEntries(entries, oneTimeCodesOnly: false, onSelect: { [weak self] entry, field in
                guard self?.requestNumber == asked else { return }
                self?.insert(field, of: entry)
            }, onCancel: self.current { [weak self] in self?.cancel(.userCanceled) })
            return nil
        }
    }

    @available(iOS 18.0, *)
    private func insert(_ field: VaultTextField, of entry: LoginEntry) {
        let origin = entry.origin
        run(stale: nil) { backend in
            let text: String
            switch field {
            case .username:
                text = entry.user
            case .password:
                text = try await backend.fillPassword(PasswordFillRequest(
                    recordID: entry.recordID, serviceURL: origin, expectedUser: entry.user)).password
            case .oneTimeCode:
                text = try await backend.oneTimeCode(recordID: entry.recordID, serviceURL: origin)
            }
            return { await self.extensionContext.completeRequest(withTextToInsert: text) }
        }
    }
    #endif

    // MARK: Signals

    // The system calls these with no user interface and expects none: they only write the signal down and drop the
    // identity, and neither needs a key. A signal that cannot be written down is lost: the system takes no
    // answer here. They are iOS 26 / macOS 26 entry points.

    #if compiler(>=6.2)
    open override func reportUnknownPublicKeyCredential(forRelyingParty relyingParty: String, credentialID: Data) {
        guard let environment = readyEnvironment() else { return }
        try? environment.signals?.unknownCredential(rpID: relyingParty, credentialID: credentialID)
        let record = IdentityRecord.passkey(recordID: Base64URL.encode(credentialID), rpID: relyingParty,
                                            userName: "", credentialID: credentialID, userHandle: Data())
        Task { await environment.identitySync?.forget(record) }
    }

    open override func reportPublicKeyCredentialUpdate(forRelyingParty relyingParty: String, userHandle: Data,
                                                       newName: String) {
        try? readyEnvironment()?.signals?.renamed(rpID: relyingParty, userHandle: userHandle, name: newName)
    }

    open override func reportAllAcceptedPublicKeyCredentials(forRelyingParty relyingParty: String, userHandle: Data,
                                                             acceptedCredentialIDs: [Data]) {
        try? readyEnvironment()?.signals?.allAcceptedCredentials(rpID: relyingParty, userHandle: userHandle,
                                                                 credentialIDs: acceptedCredentialIDs)
    }

    #endif

    private func readyEnvironment() -> ProviderEnvironment? {
        if environment == nil { environment = makeEnvironment() }
        return environment
    }

    // MARK: Save and generate (iOS 26.2)

    #if os(iOS) && compiler(>=6.2.3)
    @available(iOS 26.2, *)
    open override func performWithoutUserInteractionIfPossible(savePasswordRequest: ASSavePasswordRequest) {
        // A save needs the person verified: that needs the sheet.
        begin()
        cancel(.userInteractionRequired)
    }

    @available(iOS 26.2, *)
    open override func prepareInterface(for savePasswordRequest: ASSavePasswordRequest) {
        begin()
        let service = savePasswordRequest.serviceIdentifier
        let url = Self.serviceURL(of: service)
        let request = PasswordSaveRequest(serviceURL: url,
                                          title: savePasswordRequest.title ?? "",
                                          user: savePasswordRequest.credential.user,
                                          password: savePasswordRequest.credential.password)
        presentSavePassword(site: url, userName: request.user, onSave: current { [weak self] in
            self?.save(request) { await self?.extensionContext.completeSavePasswordRequest() }
        }, onCancel: current { [weak self] in
            self?.cancel(.userCanceled)
        })
    }

    @available(iOS 26.2, *)
    open override func performWithoutUserInteraction(generatePasswordsRequest: ASGeneratePasswordsRequest) {
        // Making a password reads nothing of the vault.
        begin()
        guard let password = generatePassword(rules: generatePasswordsRequest.passwordFieldPasswordRules) else {
            cancel(.failed)
            return
        }
        complete(generated: password)
    }

    @available(iOS 26.2, *)
    open override func prepareInterface(for generatePasswordsRequest: ASGeneratePasswordsRequest) {
        begin()
        guard let password = generatePassword(rules: generatePasswordsRequest.passwordFieldPasswordRules) else {
            cancel(.failed)
            return
        }
        presentGeneratedPassword(password, onUse: current { [weak self] in
            self?.complete(generated: password)
        }, onCancel: current { [weak self] in
            self?.cancel(.userCanceled)
        })
    }

    @available(iOS 26.2, *)
    private func complete(generated password: String) {
        unanswered = nil
        extensionContext.completeGeneratePasswordRequest(
            results: [ASGeneratedPassword(kind: .strong, value: password)], completionHandler: nil)
    }
    #endif

    // MARK: Saves

    /// Writes what the person agreed to save, after offering an update where the host asks for that. `finished` completes
    /// the system's request.
    func save(_ request: PasswordSaveRequest, finished: @escaping @MainActor () async -> Void) {
        showPhase(.saving)
        let asked = requestNumber
        run(task: .save, stale: nil) { backend in
            guard self.offersPasswordUpdate else {
                return await self.saved(try await backend.savePassword(request), request, finished)
            }
            switch try await backend.savePasswordOrOfferUpdate(request) {
            case .saved(let id):
                return await self.saved(id, request, finished)
            case .canUpdate(let candidate):
                guard self.requestNumber == asked else { return nil }
                self.offerUpdate(of: candidate, request, finished)
                return nil
            }
        }
    }

    private func offerUpdate(of candidate: PasswordUpdateCandidate, _ request: PasswordSaveRequest,
                             _ finished: @escaping @MainActor () async -> Void) {
        offerOpen = true
        presentPasswordUpdate(site: request.serviceURL, userName: request.user, title: candidate.title,
                              onUpdate: current { [weak self] in
            self?.take(request, finished) { try await $0.updatePassword(request, replacing: candidate) }
        }, onSaveNew: current { [weak self] in
            self?.take(request, finished) { try await $0.savePassword(request) }
        }, onCancel: current { [weak self] in
            // Once a choice is being written, it is too late to cancel it.
            guard let self, self.offerOpen else { return }
            self.cancel(.userCanceled)
        })
    }

    /// One choice per offer: a second tap would end the write the first one began.
    private func take(_ request: PasswordSaveRequest, _ finished: @escaping @MainActor () async -> Void,
                      _ write: @escaping @MainActor (CredentialBackend) async throws -> String) {
        guard offerOpen else { return }
        offerOpen = false
        showPhase(.saving)
        run(task: .save, stale: nil) { backend in
            await self.saved(try await write(backend), request, finished)
        }
    }

    private func saved(_ id: String, _ request: PasswordSaveRequest,
                       _ finished: @escaping @MainActor () async -> Void) async -> ProviderRequests.Completion {
        if let origin = ServiceOrigin.normalize(request.serviceURL),
           let service = ServiceIdentifierValue(origin: origin) {
            await remember(.password(recordID: id, service: service, user: request.user))
        }
        sendSaved()
        return finished
    }

    // MARK: Fills

    private func assertPasskey(request: ASPasskeyCredentialRequest, identity: ASPasskeyCredentialIdentity) {
        let asked = PasskeyAssertRequest(
            rpID: identity.relyingPartyIdentifier,
            clientDataHash: request.clientDataHash,
            credentialID: identity.credentialID,
            expectedUserHandle: identity.userHandle
        )
        let stale = IdentityRecord.passkey(
            recordID: identity.recordIdentifier ?? "",
            rpID: identity.relyingPartyIdentifier,
            userName: identity.userName,
            credentialID: identity.credentialID,
            userHandle: identity.userHandle
        )
        sign(asked, stale: stale)
    }

    private func sign(_ asked: PasskeyAssertRequest, stale: IdentityRecord?) {
        run(stale: stale) { backend in
            let answer = try await backend.assertPasskey(asked)
            let credential = ASPasskeyAssertionCredential(
                userHandle: answer.userHandle,
                relyingParty: asked.rpID,
                signature: answer.signature,
                clientDataHash: asked.clientDataHash,
                authenticatorData: answer.authenticatorData,
                credentialID: answer.credentialID
            )
            return { await self.extensionContext.completeAssertionRequest(using: credential) }
        }
    }

    private func fill(identity: ASPasswordCredentialIdentity) {
        guard let recordID = identity.recordIdentifier else {
            task = .fill
            report(.notFound, ending: .credentialIdentityNotFound)
            return
        }
        let url = Self.serviceURL(of: identity.serviceIdentifier)
        let asked = PasswordFillRequest(recordID: recordID, serviceURL: url, expectedUser: identity.user)
        let service = ServiceIdentifierValue(
            kind: identity.serviceIdentifier.type == .domain ? .domain : .url,
            identifier: identity.serviceIdentifier.identifier
        )
        let stale = IdentityRecord.password(recordID: recordID, service: service, user: identity.user)
        complete(password: asked, stale: stale)
    }

    private func complete(password asked: PasswordFillRequest, stale: IdentityRecord?) {
        run(stale: stale) { backend in
            let answer = try await backend.fillPassword(asked)
            let credential = ASPasswordCredential(user: answer.user, password: answer.password)
            return { self.extensionContext.completeRequest(withSelectedCredential: credential, completionHandler: nil) }
        }
    }

    // MARK: Plumbing

    /// The exact URL a system service identifier stands for: a domain is `https://<domain>`, a URL is itself.
    public static func serviceURL(of identifier: ASCredentialServiceIdentifier) -> String {
        ServiceIdentifierValue(
            kind: identifier.type == .domain ? .domain : .url,
            identifier: identifier.identifier
        ).expectedURL
    }

    /// Ends the request with a system error code.
    public final func cancel(_ code: ASExtensionError.Code) {
        openFailure = nil
        offerOpen = false
        unanswered = nil
        requests.end()
        environment?.vaultSync?.drop()
        let error = NSError(domain: ASExtensionErrorDomain, code: code.rawValue)
        if let cancelSystemRequest { return cancelSystemRequest(error) }
        extensionContext.cancelRequest(withError: error)
    }

    /// Shows why the request failed and ends it with `code` when the host's view is closed.
    private func report(_ failure: VaultProviderFailure, ending code: ASExtensionError.Code) {
        failureCount &+= 1
        let shown = failureCount
        openFailure = shown
        failureCode = code
        presentFailure(failure, during: task, onClose: { [weak self] in
            guard let self, self.openFailure == shown else { return }
            self.cancel(code)
        })
    }

    private func run(task: VaultProviderTask = .fill, stale: IdentityRecord?,
                     _ work: @escaping ProviderRequests.Work) {
        // The request has failed and waits to be closed: nothing new starts under it.
        guard openFailure == nil else { return }
        self.task = task
        guard let environment = readyEnvironment() else {
            report(.unavailable, ending: .failed)
            return
        }
        requests.run(environment.backend, stale: stale) { [weak self] backend in
            guard let completion = try await work(backend) else { return nil }
            return {
                self?.unanswered = nil
                await completion()
            }
        }
    }

    @MainActor
    private func fail(_ error: Error, stale: IdentityRecord?) async {
        switch error as? ProviderError {
        case .userCancelled?:
            cancel(.userCanceled)
        case .recordNotFound?:
            let asked = requestNumber
            if let stale, let sync = environment?.identitySync { await sync.forget(stale) }
            guard requestNumber == asked else { return }
            report(.notFound, ending: .credentialIdentityNotFound)
        case .needsApp(let reason)?:
            presentNeedsApp(reason)
        default:
            // The system gets a plain failure and no detail; the person gets the kind of it.
            report(VaultProviderFailure(error), ending: .failed)
        }
    }

    private func offerNothing(for services: [ASCredentialServiceIdentifier], oneTimeCodesOnly: Bool) {
        let sites = services.map { service in
            service.type == .domain ? service.identifier : URL(string: service.identifier)?.host() ?? service.identifier
        }
        listOpen = !oneTimeCodesOnly
        presentNoMatch(sites: sites, oneTimeCodesOnly: oneTimeCodesOnly, onClose: current { [weak self] in
            self?.cancel(.credentialIdentityNotFound)
        })
    }

    private func offerCandidates(_ candidates: [PasswordIdentityRecord], serviceURLs: [String]) {
        listOpen = true
        presentCandidates(candidates, onSelect: chosenLogin(serviceURLs: serviceURLs), onCancel: current { [weak self] in
            self?.cancel(.userCanceled)
        })
    }

    private func chosenLogin(serviceURLs: [String]) -> (PasswordIdentityRecord) -> Void {
        let origins = serviceURLs.compactMap(ServiceOrigin.normalize)
        let asked = requestNumber
        return { [weak self] chosen in
            guard let self, self.requestNumber == asked else { return }
            self.listOpen = false
            // The service the chosen login is saved for among the ones the system asked about. The vault compares the
            // exact origin again before releasing the password.
            guard let origin = origins.first(where: { chosen.origins.contains($0) }) else {
                self.task = .fill
                self.report(.notFound, ending: .credentialIdentityNotFound)
                return
            }
            self.showPhase(.verifying)
            self.complete(
                password: PasswordFillRequest(recordID: chosen.recordID, serviceURL: origin, expectedUser: chosen.user),
                stale: nil
            )
        }
    }
}
#endif
